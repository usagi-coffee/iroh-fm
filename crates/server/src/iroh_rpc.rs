use std::net::{Ipv4Addr, Ipv6Addr};
use std::str::FromStr;
use std::sync::Arc;
use std::{collections::BTreeSet, fmt::Write as _};

use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl, SecretKey, TransportAddr,
    endpoint::{BindOpts, Connection, RecvStream, SendStream, default_relay_mode, presets},
};
use iroh_mdns_address_lookup::MdnsAddressLookup;
use protocol::{BackendRequest, BackendResponse, IROH_ALPN, StreamDescriptor, TrackId};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio::time::{Duration, timeout};

use crate::error::{Error, Result};
use crate::server::MusicServer;

const RPC_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const STREAM_OPEN_TIMEOUT: Duration = Duration::from_secs(10);
const AUDIO_STREAM_PRIORITY: i32 = 100;
const COVER_STREAM_PRIORITY: i32 = -10;

#[derive(Debug, Clone, Default)]
pub struct IrohConfig {
    pub secret: Option<String>,
    pub relay: Option<String>,
    pub peers: BTreeSet<EndpointId>,
}

#[derive(Debug)]
pub struct ServerHandle {
    pub endpoint: Endpoint,
    pub task: JoinHandle<()>,
}

#[derive(Debug, Clone)]
pub struct RemoteClient {
    endpoint: Endpoint,
    addr: EndpointAddr,
    conn: Arc<Mutex<Option<Connection>>>,
    last_path: Arc<Mutex<Option<String>>>,
}

impl RemoteClient {
    pub async fn connect(endpoint_id: EndpointId, relay: Option<RelayUrl>) -> Result<Self> {
        eprintln!(
            "[server-rpc-client] local endpoint startup remote_endpoint={} relay={}",
            endpoint_id,
            relay
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_else(|| "<none>".to_string())
        );
        let addr = match relay {
            Some(relay_url) => EndpointAddr::new(endpoint_id).with_relay_url(relay_url),
            None => EndpointAddr::new(endpoint_id),
        };
        Self::connect_addr(addr).await
    }

    pub async fn connect_addr(addr: EndpointAddr) -> Result<Self> {
        Self::connect_addr_with_config(addr, IrohConfig::default()).await
    }

    pub async fn connect_addr_with_config(addr: EndpointAddr, config: IrohConfig) -> Result<Self> {
        eprintln!(
            "[server-rpc-client] local endpoint startup remote_addr={:?}",
            addr
        );
        let target_relays = addr.relay_urls().cloned().collect();
        let endpoint = endpoint_builder(&config, target_relays).bind().await?;
        eprintln!(
            "[server-rpc-client] local endpoint ready local_endpoint={}",
            endpoint.id()
        );
        let client = Self {
            endpoint,
            addr,
            conn: Arc::new(Mutex::new(None)),
            last_path: Arc::new(Mutex::new(None)),
        };
        let _ = client.connection().await?;
        Ok(client)
    }

    pub async fn request(&self, request: BackendRequest) -> Result<BackendResponse> {
        eprintln!(
            "[server-rpc-client] request start kind={}",
            request_name(&request)
        );
        let conn = self.connection().await?;
        match self
            .request_on_connection_with_timeout(&conn, &request)
            .await
        {
            Ok(BackendResponse::Error { message }) => Err(Error::InvalidRequest(message)),
            Ok(response) => {
                eprintln!(
                    "[server-rpc-client] request ok kind={}",
                    request_name(&request)
                );
                self.log_connection_path_if_changed(&conn, "request").await;
                Ok(response)
            }
            Err(error) if request.changes_remote_playback() => Err(error),
            Err(error) => {
                eprintln!(
                    "[server-rpc-client] request failed kind={} error={error}; reconnecting once",
                    request_name(&request)
                );
                self.clear_connection().await;
                let conn = self.connection().await?;
                let response = match self
                    .request_on_connection_with_timeout(&conn, &request)
                    .await?
                {
                    BackendResponse::Error { message } => {
                        return Err(Error::InvalidRequest(message));
                    }
                    response => response,
                };
                eprintln!(
                    "[server-rpc-client] request ok kind={}",
                    request_name(&request)
                );
                self.log_connection_path_if_changed(&conn, "request").await;
                Ok(response)
            }
        }
    }

    async fn request_on_connection(
        &self,
        conn: &Connection,
        request: &BackendRequest,
    ) -> Result<BackendResponse> {
        let (mut send, mut recv) = conn.open_bi().await?;
        write_json(&mut send, &request).await?;
        send.finish()?;
        read_json(&mut recv).await
    }

    async fn request_on_connection_with_timeout(
        &self,
        conn: &Connection,
        request: &BackendRequest,
    ) -> Result<BackendResponse> {
        timeout(RPC_TIMEOUT, self.request_on_connection(conn, request))
            .await
            .map_err(|_| Error::Timeout(format!("rpc {}", request_name(request))))?
    }

    pub async fn stream_open(&self, track_id: TrackId) -> Result<(StreamDescriptor, RecvStream)> {
        eprintln!("[server-rpc-client] stream start track_id={}", track_id.0);
        let conn = self.connection().await?;
        match self.stream_on_connection(&conn, track_id.clone()).await {
            Ok(stream) => {
                self.log_connection_path_if_changed(&conn, "stream").await;
                Ok(stream)
            }
            Err(error) => {
                eprintln!(
                    "[server-rpc-client] stream failed track_id={} error={error}; reconnecting once",
                    track_id.0
                );
                self.clear_connection().await;
                let conn = self.connection().await?;
                self.stream_on_connection(&conn, track_id).await
            }
        }
    }

    async fn stream_on_connection(
        &self,
        conn: &Connection,
        track_id: TrackId,
    ) -> Result<(StreamDescriptor, RecvStream)> {
        let (descriptor, recv) = timeout(
            STREAM_OPEN_TIMEOUT,
            self.stream_open_on_connection(conn, track_id.clone()),
        )
        .await
        .map_err(|_| Error::Timeout(format!("stream open {}", track_id.0)))??;
        eprintln!(
            "[server-rpc-client] stream descriptor track_id={} file_size={} content_type={} transfer_timeout=disabled",
            descriptor.track_id.0, descriptor.file_size, descriptor.content_type
        );
        Ok((descriptor, recv))
    }

    async fn stream_open_on_connection(
        &self,
        conn: &Connection,
        track_id: TrackId,
    ) -> Result<(StreamDescriptor, RecvStream)> {
        let (mut send, mut recv) = conn.open_bi().await?;
        write_json(&mut send, &BackendRequest::OpenStream { track_id }).await?;
        send.finish()?;
        let descriptor = match read_response(&mut recv).await? {
            BackendResponse::Stream(stream) => stream,
            _ => {
                return Err(Error::InvalidRequest(
                    "backend returned unexpected response for stream".to_string(),
                ));
            }
        };
        Ok((descriptor, recv))
    }

    async fn connection(&self) -> Result<Connection> {
        let mut guard = self.conn.lock().await;
        if let Some(conn) = guard.as_ref() {
            return Ok(conn.clone());
        }

        eprintln!("[server-rpc-client] connecting backend transport");
        let conn = timeout(
            CONNECT_TIMEOUT,
            self.endpoint.connect(self.addr.clone(), IROH_ALPN),
        )
        .await
        .map_err(|_| Error::Timeout("connect backend transport".to_string()))??;
        eprintln!(
            "[server-rpc-client] backend transport connected remote_endpoint={}",
            conn.remote_id()
        );
        log_connection_path("server-rpc-client", "connected", &conn);
        *self.last_path.lock().await = Some(connection_path_label(&conn));
        *guard = Some(conn.clone());
        Ok(conn)
    }

    async fn clear_connection(&self) {
        let mut guard = self.conn.lock().await;
        if let Some(conn) = guard.take() {
            conn.close(1u32.into(), b"reconnect");
        }
        *self.last_path.lock().await = None;
    }

    async fn log_connection_path_if_changed(&self, conn: &Connection, event: &str) {
        let label = connection_path_label(conn);
        let mut guard = self.last_path.lock().await;
        if guard.as_deref() != Some(label.as_str()) {
            eprintln!("[server-rpc-client] path changed event={event} {label}");
            *guard = Some(label);
        }
    }
}

pub async fn spawn_iroh_server(server: MusicServer, config: &IrohConfig) -> Result<ServerHandle> {
    spawn_iroh_server_with_port(server, config, None).await
}

pub async fn spawn_iroh_server_with_port(
    server: MusicServer,
    config: &IrohConfig,
    port: Option<u16>,
) -> Result<ServerHandle> {
    if port == Some(0) {
        return Err(Error::InvalidRequest(
            "UDP port must be between 1 and 65535".to_string(),
        ));
    }
    let builder = endpoint_builder(config, Vec::new());
    let builder = match port {
        Some(port) => bind_server_port(builder, port),
        None => builder,
    };
    let endpoint = builder.alpns(vec![IROH_ALPN.to_vec()]).bind().await?;
    eprintln!(
        "[server-rpc] listening endpoint={} udp_port={} relay={} peers={}",
        endpoint.id(),
        port.map_or_else(|| "<ephemeral>".to_string(), |port| port.to_string()),
        config.relay.as_deref().unwrap_or("<none>"),
        peer_policy_label(&config.peers)
    );
    let server = Arc::new(server);
    let allowed_peers = Arc::new(config.peers.clone());
    let endpoint_for_task = endpoint.clone();
    let task = tokio::spawn(async move {
        loop {
            let Some(incoming) = endpoint_for_task.accept().await else {
                break;
            };
            let server = Arc::clone(&server);
            let allowed_peers = Arc::clone(&allowed_peers);
            tokio::spawn(async move {
                eprintln!(
                    "[server-rpc] incoming connection remote_addr={:?}",
                    incoming.remote_addr()
                );
                match incoming.accept() {
                    Ok(accepting) => match accepting.await {
                        Ok(conn) => {
                            let remote_id = conn.remote_id();
                            if !allowed_peers.is_empty() && !allowed_peers.contains(&remote_id) {
                                eprintln!(
                                    "[server-rpc] rejected connection remote_endpoint={} allowed_peers={}",
                                    remote_id,
                                    peer_policy_label(&allowed_peers)
                                );
                                conn.close(1u32.into(), b"peer not allowed");
                                return;
                            }
                            eprintln!(
                                "[server-rpc] accepted connection remote_endpoint={}",
                                remote_id
                            );
                            log_connection_path("server-rpc", "accepted", &conn);
                            loop {
                                match conn.accept_bi().await {
                                    Ok((send, recv)) => {
                                        let server = Arc::clone(&server);
                                        let remote_id = remote_id.to_string();
                                        tokio::spawn(async move {
                                            if let Err(error) =
                                                handle_rpc_stream(server, remote_id, send, recv)
                                                    .await
                                            {
                                                eprintln!("iroh rpc stream failed: {error}");
                                            }
                                        });
                                    }
                                    Err(error) => {
                                        eprintln!(
                                            "[server-rpc] connection closed remote_endpoint={} error={error}",
                                            remote_id
                                        );
                                        break;
                                    }
                                }
                            }
                        }
                        Err(error) => {
                            eprintln!("[server-rpc] accepting connection failed: {error}")
                        }
                    },
                    Err(error) => eprintln!("[server-rpc] incoming.accept failed: {error}"),
                }
            });
        }
    });
    Ok(ServerHandle { endpoint, task })
}

async fn handle_rpc_stream(
    server: Arc<MusicServer>,
    remote_identity: String,
    mut send: SendStream,
    mut recv: RecvStream,
) -> Result<()> {
    let request: BackendRequest = read_json(&mut recv).await?;
    eprintln!("[server-rpc] request kind={}", request_name(&request));
    match &request {
        BackendRequest::OpenStream { .. } => send.set_priority(AUDIO_STREAM_PRIORITY)?,
        BackendRequest::GetCoverArt { .. } => send.set_priority(COVER_STREAM_PRIORITY)?,
        _ => {}
    }
    match request {
        BackendRequest::OpenStream { track_id } => {
            let response = match server.handle_for_identity(
                BackendRequest::OpenStream { track_id },
                Some(&remote_identity),
            ) {
                Ok(response) => response,
                Err(error) => {
                    eprintln!("[server-rpc] stream request failed: {error}");
                    write_json(
                        &mut send,
                        &BackendResponse::Error {
                            message: error.to_string(),
                        },
                    )
                    .await?;
                    send.finish()?;
                    return Ok(());
                }
            };
            let BackendResponse::Stream(stream) = response else {
                eprintln!("[server-rpc] stream request returned non-stream response");
                write_json(
                    &mut send,
                    &BackendResponse::Error {
                        message: "unexpected stream response".to_string(),
                    },
                )
                .await?;
                send.finish()?;
                return Ok(());
            };
            write_json(&mut send, &BackendResponse::Stream(stream.clone())).await?;
            let full_path = stream.path.clone();
            let mut file = tokio::fs::File::open(&full_path).await?;
            eprintln!(
                "[server-rpc] stream sending path={} bytes={}",
                full_path.display(),
                stream.file_size
            );
            tokio::io::copy(&mut file, &mut send).await?;
            send.finish()?;
        }
        other => {
            // Opening an audio device or seeking a decoder can block. Keep it
            // off the I/O executor that serves other peers and audio streams.
            let result = if matches!(other, BackendRequest::RemotePlayback(_)) {
                tokio::task::spawn_blocking(move || {
                    server.handle_for_identity(other, Some(&remote_identity))
                })
                .await
                .map_err(std::io::Error::other)?
            } else {
                server.handle_for_identity(other, Some(&remote_identity))
            };
            let response = match result {
                Ok(response) => response,
                Err(error) => {
                    eprintln!("[server-rpc] request failed: {error}");
                    BackendResponse::Error {
                        message: error.to_string(),
                    }
                }
            };
            write_json(&mut send, &response).await?;
            send.finish()?;
        }
    }
    Ok(())
}

fn log_connection_path(prefix: &str, event: &str, conn: &Connection) {
    eprintln!(
        "[{prefix}] path event={event} {}",
        connection_path_label(conn)
    );
}

fn connection_path_label(conn: &Connection) -> String {
    let paths = conn.paths();
    let Some(path) = paths.iter().find(|path| path.is_selected()) else {
        return "type=unknown selected_path=<none>".to_string();
    };
    let kind = if path.is_relay() {
        "relay"
    } else if path.is_ip() {
        "direct"
    } else {
        "custom"
    };
    let rtt = format!(" rtt_ms={}", path.rtt().as_millis());
    format!(
        "type={} selected_path={:?} remote_addr={}{}",
        kind,
        path.id(),
        transport_addr_label(path.remote_addr()),
        rtt
    )
}

fn transport_addr_label(addr: &TransportAddr) -> String {
    match addr {
        TransportAddr::Relay(relay) => format!("relay:{relay}"),
        TransportAddr::Ip(addr) => format!("ip:{addr}"),
        TransportAddr::Custom(addr) => format!("custom:{addr}"),
        other => format!("unknown:{other:?}"),
    }
}

fn peer_policy_label(peers: &BTreeSet<EndpointId>) -> String {
    if peers.is_empty() {
        return "open".to_string();
    }

    let mut label = String::from("allow:");
    for (index, peer) in peers.iter().enumerate() {
        if index > 0 {
            label.push(',');
        }
        let _ = write!(label, "{peer}");
    }
    label
}

fn endpoint_builder(config: &IrohConfig, target_relays: Vec<RelayUrl>) -> iroh::endpoint::Builder {
    let mut builder = Endpoint::builder(presets::N0).address_lookup(MdnsAddressLookup::builder());
    if let Some(secret) = &config.secret {
        let secret = SecretKey::from_str(secret)
            .map_err(|error| Error::InvalidRequest(format!("invalid --secret: {error}")))
            .expect("validated secret");
        builder = builder.secret_key(secret);
    }
    if let Some(relay) = &config.relay {
        let relay: RelayUrl = relay
            .parse()
            .map_err(|error| Error::InvalidRequest(format!("invalid --relay: {error}")))
            .expect("validated relay");
        builder = builder.relay_mode(RelayMode::custom([relay]));
    } else if !target_relays.is_empty() {
        builder = builder.relay_mode(relay_mode_with_n0_fallback(target_relays));
    }
    builder
}

fn bind_server_port(builder: iroh::endpoint::Builder, port: u16) -> iroh::endpoint::Builder {
    builder
        .clear_ip_transports()
        .bind_addr((Ipv4Addr::UNSPECIFIED, port))
        .expect("IPv4 wildcard address is valid")
        .bind_addr_with_opts(
            (Ipv6Addr::UNSPECIFIED, port),
            BindOpts::default().set_is_required(false),
        )
        .expect("IPv6 wildcard address is valid")
}

fn relay_mode_with_n0_fallback(target_relays: Vec<RelayUrl>) -> RelayMode {
    let relay_map = RelayMode::custom(target_relays).relay_map();
    relay_map.extend(&default_relay_mode().relay_map());
    RelayMode::Custom(relay_map)
}

async fn write_json<T: serde::Serialize>(
    send: &mut iroh::endpoint::SendStream,
    value: &T,
) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    let len = u32::try_from(bytes.len())
        .map_err(|_| Error::InvalidRequest("message too large".to_string()))?;
    send.write_u32(len).await?;
    send.write_all(&bytes).await?;
    Ok(())
}

async fn read_json<T: serde::de::DeserializeOwned>(
    recv: &mut iroh::endpoint::RecvStream,
) -> Result<T> {
    let len = recv.read_u32().await?;
    let mut bytes = vec![0_u8; len as usize];
    recv.read_exact(&mut bytes).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

async fn read_response(recv: &mut iroh::endpoint::RecvStream) -> Result<BackendResponse> {
    match read_json(recv).await? {
        BackendResponse::Error { message } => Err(Error::InvalidRequest(message)),
        response => Ok(response),
    }
}

fn request_name(request: &BackendRequest) -> &'static str {
    match request {
        BackendRequest::GetLibrarySummary => "GetLibrarySummary",
        BackendRequest::GetLibrarySnapshot { .. } => "GetLibrarySnapshot",
        BackendRequest::ListArtists => "ListArtists",
        BackendRequest::ListAlbums => "ListAlbums",
        BackendRequest::ListTracks => "ListTracks",
        BackendRequest::GetStarred => "GetStarred",
        BackendRequest::GetStarredWithKey { .. } => "GetStarredWithKey",
        BackendRequest::SetStarred { .. } => "SetStarred",
        BackendRequest::SetStarredWithKey { .. } => "SetStarredWithKey",
        BackendRequest::ListPlaylists => "ListPlaylists",
        BackendRequest::GetPlaylist { .. } => "GetPlaylist",
        BackendRequest::CreatePlaylist { .. } => "CreatePlaylist",
        BackendRequest::UpdatePlaylist { .. } => "UpdatePlaylist",
        BackendRequest::DeletePlaylist { .. } => "DeletePlaylist",
        BackendRequest::ReorderPlaylists { .. } => "ReorderPlaylists",
        BackendRequest::GetArtist { .. } => "GetArtist",
        BackendRequest::GetAlbum { .. } => "GetAlbum",
        BackendRequest::GetAlbumTracks { .. } => "GetAlbumTracks",
        BackendRequest::GetTrack { .. } => "GetTrack",
        BackendRequest::GetTrackLyrics { .. } => "GetTrackLyrics",
        BackendRequest::GetCoverArt { .. } => "GetCoverArt",
        BackendRequest::ResolveId { .. } => "ResolveId",
        BackendRequest::Search { .. } => "Search",
        BackendRequest::OpenStream { .. } => "OpenStream",
        BackendRequest::RemotePlayback(_) => "RemotePlayback",
    }
}

#[cfg(test)]
mod tests {
    use std::net::UdpSocket;

    use super::*;

    #[tokio::test]
    async fn server_can_bind_all_ip_sockets_to_a_fixed_port() {
        let reservation = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).expect("reserve UDP port");
        let port = reservation.local_addr().expect("reserved address").port();
        drop(reservation);

        let builder = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled);
        let endpoint = bind_server_port(builder, port)
            .bind()
            .await
            .expect("bind endpoint to fixed port");
        let sockets = endpoint.bound_sockets();

        assert!(sockets.iter().any(std::net::SocketAddr::is_ipv4));
        assert!(sockets.iter().all(|addr| addr.port() == port));

        endpoint.close().await;
    }
}
