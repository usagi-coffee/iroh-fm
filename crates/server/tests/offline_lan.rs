use std::net::{Ipv4Addr, TcpListener, UdpSocket};
use std::path::PathBuf;
use std::process::Stdio;
use std::str::FromStr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use iroh::{
    Endpoint, EndpointAddr, RelayMode,
    endpoint::{Connection, presets},
};
use iroh_tickets::endpoint::EndpointTicket;
use protocol::RemotePlaybackCommand;
use server::{BackendRequest, BackendResponse, IROH_ALPN};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::time::timeout;

struct MusicDir(PathBuf);

impl MusicDir {
    fn new() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "iroh-fm-offline-lan-test-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for MusicDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn server_command(music: &MusicDir, relay: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_iroh-fm"));
    command
        .arg("--music-dir")
        .arg(&music.0)
        .args(["--relay", relay]);
    command
}

async fn start_server(command: &mut Command) -> (Child, EndpointTicket) {
    let mut child = command
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("start server");
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let ticket = timeout(Duration::from_secs(10), async {
        let mut ready = false;
        while let Some(line) = lines.next_line().await.expect("read server output") {
            ready |= line.starts_with("server backend ready:");
            if let Some(ticket) = line.strip_prefix("ticket=") {
                assert!(ready, "server must report ready before printing its ticket");
                return EndpointTicket::from_str(ticket).expect("parse server ticket");
            }
        }
        panic!("server exited without printing a ticket");
    })
    .await
    .expect("server must print a LAN ticket without waiting for its relay");
    // Keep stdout open: later address updates must not encounter a broken pipe.
    tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
    (child, ticket)
}

async fn rpc(connection: &Connection, request: BackendRequest) -> BackendResponse {
    let (mut send, mut recv) = connection.open_bi().await.unwrap();
    let bytes = serde_json::to_vec(&request).unwrap();
    send.write_u32(bytes.len().try_into().unwrap())
        .await
        .unwrap();
    send.write_all(&bytes).await.unwrap();
    send.finish().unwrap();
    let length = recv.read_u32().await.unwrap();
    let mut bytes = vec![0; length as usize];
    recv.read_exact(&mut bytes).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

async fn check_direct_rpc(client: &Endpoint, address: EndpointAddr, remote: bool) {
    timeout(Duration::from_secs(10), async {
        let connection = client
            .connect(address, IROH_ALPN)
            .await
            .expect("connect directly without relay or discovery");
        let response = rpc(&connection, BackendRequest::GetLibrarySummary).await;
        assert!(matches!(response, BackendResponse::LibrarySummary(_)));
        let response = rpc(
            &connection,
            BackendRequest::RemotePlayback(RemotePlaybackCommand::Volume(0.25)),
        )
        .await;
        if remote {
            assert!(
                matches!(response, BackendResponse::RemotePlayback(state) if state.volume == 0.25)
            );
        } else {
            assert!(matches!(response, BackendResponse::Error { .. }));
        }
        assert!(
            connection
                .paths()
                .iter()
                .any(|path| path.is_selected() && path.is_ip()),
            "RPC must use a direct IP path"
        );
        connection.close(0u32.into(), b"test complete");
    })
    .await
    .expect("direct LAN RPC must not wait for a relay");
}

#[tokio::test]
async fn offline_startup_ticket_supports_direct_rpc_and_server_restart() {
    let music = MusicDir::new();
    // Reserve a TCP listener that never answers the relay handshake. This keeps
    // the relay unavailable without relying on public DNS or changing networking.
    let relay = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let relay_url = format!("https://{}", relay.local_addr().unwrap());
    let reservation = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = reservation.local_addr().unwrap().port();
    drop(reservation);

    // Keep the identity and port so the original ticket survives a restart.
    let command = || {
        let mut command = server_command(&music, &relay_url);
        command.args(["--secret", &"07".repeat(32), "--port", &port.to_string()]);
        command
    };
    let (mut server, ticket) = start_server(&mut command()).await;
    let address = ticket.endpoint_addr();
    assert!(
        address.ip_addrs().next().is_some(),
        "ticket needs IP addresses"
    );
    assert!(address.ip_addrs().all(|addr| addr.port() == port));

    // No relay and no address lookup on the client: only the ticket's IP
    // addresses can make this work, just as Android needs without mDNS.
    let client = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .bind()
        .await
        .unwrap();
    let direct_address = address
        .ip_addrs()
        .fold(EndpointAddr::new(address.id), |addr, ip| {
            addr.with_ip_addr(*ip)
        });
    check_direct_rpc(&client, direct_address.clone(), false).await;
    server.kill().await.unwrap();
    server.wait().await.unwrap();

    // The ticket stays valid when the operator restarts with a different output policy.
    let (mut restarted, new_ticket) = start_server(command().arg("--remote")).await;
    assert_eq!(new_ticket.endpoint_addr().id, address.id);
    check_direct_rpc(&client, direct_address, true).await;
    client.close().await;

    // Also dial the unmodified, saved ticket with an unavailable relay
    // configured on the client. A bad relay must not prevent a good IP path.
    let client = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::custom([relay_url.parse().unwrap()]))
        .bind()
        .await
        .unwrap();
    check_direct_rpc(&client, address.clone(), true).await;
    client.close().await;

    #[cfg(unix)]
    {
        assert!(
            Command::new("kill")
                .args(["-s", "INT", &restarted.id().unwrap().to_string()])
                .status()
                .await
                .unwrap()
                .success()
        );
        assert!(
            timeout(Duration::from_secs(10), restarted.wait())
                .await
                .expect("Ctrl-C must not wait for a relay")
                .unwrap()
                .success(),
            "server must handle Ctrl-C and shut down cleanly while offline"
        );
    }
    #[cfg(not(unix))]
    {
        restarted.kill().await.unwrap();
        restarted.wait().await.unwrap();
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn named_server_output_uses_only_the_chosen_pcm() {
    let music = MusicDir::new();
    // A one-frame, 8 kHz, mono PCM WAV is enough to open the server's output.
    std::fs::write(music.0.join("tone.wav"), b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x02\0\0\0\0\x40").unwrap();
    let captured = music.0.join("output.wav");
    let config = music.0.join("alsa.conf");
    // Only the child sees these outputs. The default discards samples; the
    // named output writes them to a file instead of any physical speakers.
    std::fs::write(
        &config,
        format!(
            r#"
        <confdir:alsa.conf>
        pcm.!default {{ type null }}
        pcm.iroh_test_left {{ type null hint {{ show on description "Twin Speakers" }} }}
        pcm.iroh_test_right {{ type null hint {{ show on description "Twin Speakers" }} }}
        pcm.iroh_test_output {{
            type file
            slave.pcm "null"
            file "{}"
            format "wav"
            hint {{ show on description "Studio Speakers" }}
        }}
    "#,
            captured.display()
        ),
    )
    .unwrap();

    let client = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .bind()
        .await
        .unwrap();
    for (name, expected_error) in [
        ("Studio Speakers", None),
        ("iroh_test_output", None),
        ("alsa:iroh_test_output", None),
        ("Missing Speakers", Some("not found")),
        ("Twin Speakers", Some("use the device ID")),
    ] {
        let (mut server, ticket) = start_server(
            server_command(&music, "https://127.0.0.1:9")
                .args(["--remote-output", name])
                .env("ALSA_CONFIG_PATH", &config),
        )
        .await;
        timeout(Duration::from_secs(10), async {
            let conn = client
                .connect(ticket.endpoint_addr().clone(), IROH_ALPN)
                .await
                .unwrap();
            let BackendResponse::Tracks(tracks) = rpc(&conn, BackendRequest::ListTracks).await
            else {
                panic!("expected tracks")
            };
            let play = RemotePlaybackCommand::Play {
                queue: vec![tracks[0].id.clone()],
                index: 0,
                position: 0.0,
                paused: false,
                if_idle: false,
            };
            let response = rpc(&conn, BackendRequest::RemotePlayback(play)).await;
            if let Some(reason) = expected_error {
                assert!(matches!(response, BackendResponse::Error { message } if message.contains(name) && message.contains(reason)));
            } else {
                assert!(
                    matches!(response, BackendResponse::RemotePlayback(_)),
                    "{response:?}"
                );
                while std::fs::metadata(&captured).map_or(0, |file| file.len()) == 0 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                rpc(
                    &conn,
                    BackendRequest::RemotePlayback(RemotePlaybackCommand::Stop),
                )
                .await;
                let mut header = [0; 36];
                std::io::Read::read_exact(&mut std::fs::File::open(&captured).unwrap(), &mut header).unwrap();
                assert_eq!(u16::from_le_bytes(header[20..22].try_into().unwrap()), 1);
                assert_eq!(u16::from_le_bytes(header[34..36].try_into().unwrap()), 32);
                assert_eq!(u32::from_le_bytes(header[24..28].try_into().unwrap()), 48_000);
                // Each stereo S32 write is one 50 ms ALSA period after the WAV header.
                let bytes = std::fs::metadata(&captured).unwrap().len() - 44;
                assert_eq!(bytes % (2400 * 2 * 4), 0);
                std::fs::remove_file(&captured).unwrap();
            }
        })
        .await
        .expect("server must select the requested output or return an error");
        server.kill().await.unwrap();
    }
    client.close().await;
}
