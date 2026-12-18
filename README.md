# iroh-fm - unstoppable music server

<img src="extra/iroh-fm.png" align="right" width="180" height="180" alt="iroh-fm project icon" />

**Ever wanted to share your music library with your friends?** With `iroh-fm`, it is as easy as sending them a URL. They open the link and your library is ready to play. No account, native app, public IP address, port forwarding, or permission from your firewall or NAT is required.

The real music server runs on your own bare metal at home, and nothing stops it. You do not need to expose ports, obtain a public IP address, configure a reverse proxy, or move your library into somebody else's cloud. When a direct path is unavailable, iroh can carry the end-to-end encrypted connection through a relay over TCP port 443. That means `iroh-fm` can work from many restrictive or firewalled networks that block inbound traffic, UDP, and almost everything except ordinary web traffic.

The host does not need to be a traditional server. Run `iroh-fm` on a desktop, laptop, NAS, home server, or even an Android phone, then listen from anywhere using any modern browser. It is your unstoppable personal music server with a private, end-to-end encrypted connection.

## [Open the web player](https://usagi-coffee.github.io/iroh-fm/)

Start the server, copy its [iroh](https://iroh.computer/) endpoint ticket, and share it with the people you trust. The same ticket works from a phone, tablet, laptop, or desktop wherever they can open the web player.

**The website is fully static.** It is only HTML, CSS, JavaScript, and WebAssembly hosted on GitHub Pages. There is no application backend, no SSR, and no server-side code behind the website. The browser connects directly to the `iroh-fm` server running on your or your friend's device.

![iroh.fm web player with the track list and album browser](extra/web.png)

## Why “unstoppable”?

- **Run it almost anywhere on infrastructure you control:** keep the server and music library on your own desktop, laptop, NAS, home server, VPS, Android phone, or any other device that can run the `iroh-fm` binary and read your music directory.
- **Connect across NAT and restrictive networks:** the endpoint ticket lets clients reach your server without port forwarding, a public IP address, or a public HTTP endpoint. When direct connectivity is blocked, iroh can fall back to an encrypted relay connection over TCP port 443, which most networks permit for HTTPS traffic.
- **Use any modern device:** open the static web player on a phone, tablet, laptop, or desktop without installing a native client. Native apps are optional when you want a direct connection instead of the browser's relay-only transport.
- **No application middleman:** the browser talks to your iroh endpoint, not to a hosted iroh-fm API service.
- **End-to-end encrypted:** browser connections travel through an iroh relay because browsers cannot open UDP sockets, but the relay only forwards encrypted traffic and cannot read your music.
- **Portable client:** the web player is just static files and can be hosted on GitHub Pages, another static host, or locally.
- **Stable identity and access control:** optionally give clients a persistent secret and allowlist their endpoint IDs on the server.

## Quick start

Install the server:

```fish
cargo install --git https://github.com/usagi-coffee/iroh-fm server
```

Point it at your music library:

```fish
iroh-fm --music-dir /path/to/music
```

The server scans and indexes the library, watches it for changes, and prints an iroh endpoint ticket. For the [iroh-fm web player](https://usagi-coffee.github.io/iroh-fm/), wait for relay connectivity and use the latest printed ticket; the first startup ticket may contain only LAN addresses usable by native clients. Paste the ticket into the web player and connect.

To use the server's speakers, start it with `iroh-fm --music-dir /path/to/music --remote`, then select **Play on server** in the player's top bar. Playback stays on the client until you select it. The queue and volume are shared by everyone controlling the server; the slider changes the server player's volume, not the host's system volume or the client's saved volume. Switch the toggle off to bring the current track back to your device.

In the Android app, you can also use the phone's volume buttons while the app is visible and the server is playing. If playback is paused or Android routes the buttons elsewhere, use the **Server volume** slider.

To choose a specific output instead of the default, use `iroh-fm --music-dir /path/to/music --remote-output "USB Speakers"`. This enables server playback on its own. Use the exact output name or device ID. On Linux, `aplay -L` shows ALSA PCM names you can use. If the device is unavailable when playback starts, the player reports an error instead of using different speakers.

Server playback supports MP3, FLAC, AAC/M4A, Ogg Vorbis and PCM WAV. The server process needs access to the audio output (for a Linux container, expose the host audio device). Building the server on Linux requires the ALSA development package, such as `libasound2-dev` on Debian. Use `--peer` to restrict who can control the speakers.

To prepare a link that opens the library directly, place the server ticket in the URL fragment:

```fish
https://usagi-coffee.github.io/iroh-fm/#ticket=SERVER_TICKET
```

If the server allowlists a specific client identity, include that client's secret as well:

```fish
https://usagi-coffee.github.io/iroh-fm/#ticket=SERVER_TICKET&secret=CLIENT_SECRET
```

URL-encode the ticket and secret if they contain reserved URL characters. Everything after `#` stays inside the recipient's browser and is never included in the request sent to GitHub Pages or another static host. Anyone who receives a link containing a client secret can use that identity, so only send it to people you trust.

For a stable server identity, a custom relay, or a client allowlist:

```fish
iroh-fm \
  --music-dir /path/to/music \
  --secret your-server-secret \
  --port 50608 \
  --relay https://relay.example.com \
  --peer allowed-client-endpoint-id
```

`--port` pins the iroh UDP sockets to that port instead of choosing an ephemeral one. Use it together with `--secret` and a stable LAN IP (for example, a DHCP reservation) when you need direct addresses in an existing ticket to remain valid after a server restart, and allow that UDP port through the host firewall.

The server starts serving and prints a ticket without waiting for a relay. Desktop and Android can use the ticket's LAN IP addresses even when the internet or relay is unavailable; on Android, use the full ticket because mDNS discovery is disabled. Devices must be able to reach one another on the LAN (guest Wi-Fi/client isolation can prevent this).

New `ticket=` lines are printed when the server's advertised addresses change, including when a relay becomes available. Use the latest ticket when sharing with remote or browser clients. A startup ticket may contain only local addresses; browser/PWA connections still require a reachable relay, even on the same LAN. A configured `--relay` URL is included in tickets but does not guarantee that the relay is connected.

`--peer` is repeatable. Leave it out to accept any client that has the server ticket. The web player can generate and retain its own client secret; its endpoint ID is available in Settings for allowlisting.

## Apps

| App     | Get it                                                                                     |
| ------- | ------------------------------------------------------------------------------------------ |
| Web     | [Open the web player](https://usagi-coffee.github.io/iroh-fm/)                             |
| Desktop | [Download a Desktop release](https://github.com/usagi-coffee/iroh-fm/releases?q=desktop-)  |
| Android | [Download an Android release](https://github.com/usagi-coffee/iroh-fm/releases?q=android-) |

## Web player

The first-party player is a client-rendered Svelte SPA with no SSR and no HTTP application backend. It includes:

- a virtualized song list and album browser
- progressive playback with next-track prefetching
- persistent Cache Storage for songs and covers
- an offline-only media mode
- per-identity or custom-key starred collections
- shareable ticket links that keep credentials in the URL fragment
- installable PWA support
- responsive desktop and mobile layouts

Browser iroh connections are currently relay-only. Their HTTPS-compatible relay transport uses TCP port 443, allowing the player to work across many networks that block unusual protocols or ports. The server ticket must contain a reachable relay, or you can configure relay addresses in the advanced connection editor.

To run the web player locally:

```fish
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
bun install
bun run dev
```

See [`packages/web/README.md`](packages/web/README.md) for static builds and GitHub Pages deployment.

## Android app (TWA)

The Android app keeps the same Svelte interface as the PWA, but its transport and
player do not depend on JavaScript remaining alive. A native Rust iroh client can
negotiate a direct peer-to-peer path to the music server when one is available,
falling back to the configured relay when it is not.

Playback runs in an Android Media3 foreground service. The current track keeps
playing with the screen off or while the TWA is suspended, and the service can
download and advance through the queue without waking the web page. When the app
is opened again, the TWA bridge synchronizes the native queue, current track,
playback position, download progress, and controls back into the Svelte UI.

> [!WARNING]
> The Android app requires an installed Chromium-family Custom Tabs provider,
> such as Chrome, Chromium, Vanadium, Bromite/Cromite, Brave, Edge, or Vivaldi.
> It selects that provider directly instead of using Firefox even when Firefox is
> the device's default browser.

Download the signed APK from [Android releases](https://github.com/usagi-coffee/iroh-fm/releases?q=android-).

See [`android/README.md`](android/README.md) for build, signing, and Digital Asset Links setup.

## Desktop app

The desktop app uses Tauri 3 alpha. Linux uses the experimental
[Qt runtime](https://github.com/tauri-apps/tauri/pull/16529) with the system's
Qt WebEngine and native Wayland or X11 windows. Windows and macOS bundle
[Chromium Embedded Framework](https://v3.tauri.app/develop/cef/). The native
iroh client connects directly to the music server when possible and falls
back to its configured relay.

WebKit, CEF and Qt WebEngine use separate profiles. Before switching engines,
save your server ticket and client secret privately. Enter them under
**Advanced** to keep your client identity. The first launch needs a connection
to load the hosted player and populate the new profile's service worker cache.

[Rodio](https://github.com/RustAudio/rodio) handles audio decoding and playback.
The native player prepares the next queue item ahead of time. Selecting a new
track overlaps both songs with a 1.5-second fade-out/fade-in transition. Playback
position, loading state, queue changes, and play, pause, seek, volume, next, and
previous controls are synchronized with the Svelte interface through the common
player facade. The native client caches tracks and covers on disk.

Linux builds need Qt 6.8 or newer with WebEngine, WebChannel and the Qt Base
private headers for Wayland handles. On Fedora, install `qt6-qtwebengine-devel`,
`qt6-qtwebchannel-devel` and `qt6-qtbase-private-devel`. Windows and macOS
builds need CMake and Ninja and download Chromium on the first build.

Run it in development mode or build an installer from `packages/web`:

```sh
bun run desktop:dev
bun run desktop:build
```

On Fedora, build only the native RPM package to avoid requiring AppImage's
`linuxdeploy` tooling:

```sh
bun run desktop:build:rpm
sudo dnf install ../../target/release/bundle/rpm/*.rpm
```

The Tauri crate inherits the Rust workspace version. Changes under `src-tauri`
are excluded from Vite's file watcher so Rust rebuilds do not trigger redundant
frontend reloads.

Prebuilt installers are available from [Desktop releases](https://github.com/usagi-coffee/iroh-fm/releases?q=desktop-).

## Subsonic adapter

Subsonic compatibility is available as a secondary adapter for existing players such as **Tauon**, **Strawberry**, and other Subsonic-compatible clients.

Install and run the adapter:

```fish
cargo install --git https://github.com/usagi-coffee/iroh-fm subsonic

iroh-fm-subsonic \
  --ticket your-iroh-fm-server-ticket \
  --bind 127.0.0.1:4040 \
  --username admin \
  --password admin
```

Then add `http://127.0.0.1:4040` as a Subsonic server in your player with the configured username and password. The adapter translates Subsonic HTTP requests into calls to the remote iroh music server and bridges audio back to the player.

The Subsonic service is only a compatibility facade. It does not own the library index or its semantics, and the core server contains no Subsonic route or authentication logic.

Additional adapter options:

```text
--endpoint <ID>       connect using an endpoint ID instead of a ticket
--relay <URL>         provide or override the backend relay
--secret <SECRET>     use a stable identity for the adapter and preserve playlist ownership
--bind <ADDRESS>      HTTP listen address; defaults to 127.0.0.1:4040
```

Be careful when binding the Subsonic adapter beyond localhost: unlike the iroh transport, it exposes an HTTP service that you must secure appropriately.

## Workspace

```text
crates/
  client/       native iroh RPC client
  protocol/     shared backend request and response types
  server/       music scanner, index, and iroh server
  subsonic/     optional Subsonic compatibility facade
  web-wasm/     browser wasm-bindgen bridge
packages/
  client/       reusable JavaScript/WASM browser client
  web/          Svelte/Tailwind player and Tauri desktop shell
    src-tauri/  native desktop iroh transport and Rodio player
android/        TWA shell and Media3 foreground playback service
```

The architecture deliberately keeps the music library and iroh operations protocol-agnostic. Subsonic and any future compatibility service remain sibling adapters rather than becoming the source of truth.

## Credits

- **[iroh](https://iroh.computer/)** provides the peer-to-peer networking, endpoint tickets, relays, and end-to-end encrypted transport that make `iroh-fm` possible.
- The interface uses the **[Catppuccin](https://catppuccin.com/) Mocha** palette.
- The library layout and player experience are inspired by **[Tauon Music Box](https://tauonmusicbox.rocks/)**.
