use std::time::{Duration, Instant};

use mpris_server::{
    LoopStatus, Metadata, PlaybackStatus, PlayerInterface, Property, RootInterface, Server, Signal,
    Time, TrackId,
    zbus::{self, fdo},
};
use protocol::{RemotePlaybackCommand as Command, RemotePlaybackState};
use serde::Deserialize;
use tauri::{
    Manager,
    ipc::{Channel, JavaScriptChannelId},
};
use tokio::sync::mpsc;

use super::DesktopAudio;
use crate::{DesktopState, cover};

enum Event {
    Changed(Vec<Property>),
    Seeked(Time),
    RequestMetadata(Channel<usize>, usize),
    Cover(u64, String),
}

struct ServerPlayback {
    state: RemotePlaybackState,
    updated: Instant,
    commands: Channel<Command>,
}

impl ServerPlayback {
    fn send(&self, command: Command) -> fdo::Result<()> {
        self.commands
            .send(command)
            .map_err(|error| fdo::Error::Failed(error.to_string()))
    }

    fn position(&self) -> Duration {
        let mut seconds = self.state.position;
        if self.state.playing {
            seconds += self.updated.elapsed().as_secs_f64();
        }
        if self.state.duration > 0.0 {
            seconds = seconds.min(self.state.duration);
        }
        Duration::try_from_secs_f64(seconds).unwrap_or_default()
    }
}

#[derive(Default)]
pub(super) struct Integration {
    events: Option<mpsc::UnboundedSender<Event>>,
    server: Option<ServerPlayback>,
    current: Option<(u64, usize)>,
    playing: bool,
    metadata: Metadata,
    cover_id: Option<String>,
    image: Option<tempfile::NamedTempFile>,
}

impl Integration {
    fn send(&self, event: Event) {
        if let Some(events) = &self.events {
            let _ = events.send(event);
        }
    }

    fn status(&self) -> PlaybackStatus {
        let (active, playing) = match &self.server {
            Some(server) => (server.state.track_id.is_some(), server.state.playing),
            None => (self.current.is_some(), self.playing),
        };
        if !active {
            PlaybackStatus::Stopped
        } else if playing {
            PlaybackStatus::Playing
        } else {
            PlaybackStatus::Paused
        }
    }

    fn publish_changes(&self, old_status: PlaybackStatus, mut changes: Vec<Property>) {
        let status = self.status();
        let active = status != PlaybackStatus::Stopped;
        if active != (old_status != PlaybackStatus::Stopped) {
            changes.extend([
                Property::CanPlay(active),
                Property::CanPause(active),
                Property::CanGoNext(active),
                Property::CanGoPrevious(active),
                Property::CanSeek(active),
            ]);
        }
        if status != old_status {
            changes.push(Property::PlaybackStatus(status));
        }
        if !changes.is_empty() {
            self.send(Event::Changed(changes));
        }
    }

    fn reset_metadata(&mut self, path: Option<String>) {
        self.image = None;
        self.cover_id = None;
        self.metadata = Metadata::new();
        if let Some(path) = path {
            self.metadata.set_trackid(Some(
                TrackId::try_from(path).expect("valid MPRIS track path"),
            ));
        }
    }

    fn apply_metadata(&mut self, handle: u64, track: Track) {
        self.metadata.set_title(Some(track.title));
        self.metadata.set_artist(Some([track.artist]));
        self.metadata.set_album(Some(track.album));
        self.metadata.set_length(
            track
                .duration_seconds
                .map(|seconds| Time::from_secs(seconds.into())),
        );
        self.cover_id = track.cover_art_id;
        if let Some(id) = &self.cover_id {
            self.send(Event::Cover(handle, id.clone()));
        }
    }

    fn update_server_metadata(
        &mut self,
        handle: u64,
        playback: Option<&RemotePlaybackState>,
        track: Option<Track>,
    ) -> bool {
        let old_id = self
            .server
            .as_ref()
            .and_then(|server| server.state.track_id.as_ref());
        let id = playback.and_then(|state| state.track_id.as_ref());
        let mut changed = old_id != id;
        if changed {
            self.reset_metadata(id.map(|id| {
                let key = blake3::hash(id.0.as_bytes());
                format!("/fm/iroh/desktop/server/{handle}/{key}")
            }));
        }
        let (Some(id), Some(state)) = (id, playback) else {
            return changed;
        };
        if self.metadata.title().is_none()
            && let Some(track) = track.filter(|track| track.id == id.0)
        {
            self.apply_metadata(handle, track);
            changed = true;
        }
        if state.duration > 0.0
            && let Ok(duration) = Duration::try_from_secs_f64(state.duration)
            && self.metadata.length() != Some(time(duration))
        {
            self.metadata.set_length(Some(time(duration)));
            changed = true;
        }
        changed
    }

    pub(super) fn seeked(&self, position: Duration) {
        self.send(Event::Seeked(time(position)));
    }

    fn publish_metadata(&self) {
        self.send(Event::Changed(vec![Property::Metadata(
            self.metadata.clone(),
        )]));
    }
}

fn time(duration: Duration) -> Time {
    Time::from_micros(duration.as_micros() as i64)
}

pub(super) fn sync(audio: &mut DesktopAudio) {
    if audio.mpris.events.is_none() || audio.mpris.server.is_some() {
        return;
    }
    // The outgoing player is still audible while its replacement downloads.
    let current = if audio.loading && audio.player.as_ref().is_some_and(|player| !player.empty()) {
        audio.mpris.current
    } else {
        audio.active.front().map(|&index| (audio.generation, index))
    };
    let playing = current.is_some() && audio.playing();
    let mpris = &mut audio.mpris;
    if mpris.current == current && mpris.playing == playing {
        return;
    }

    let old_status = mpris.status();
    let mut changes = Vec::new();
    if mpris.current != current {
        mpris.current = current;
        mpris.reset_metadata(
            current
                .map(|(generation, index)| format!("/fm/iroh/desktop/track/{generation}/{index}")),
        );
        // A track ID alone would briefly blank every --follow subscriber.
        if let (Some((_, index)), Some(channel)) = (current, &audio.queue.on_metadata) {
            mpris.send(Event::RequestMetadata(channel.clone(), index));
        } else {
            changes.push(Property::Metadata(mpris.metadata.clone()));
        }
    }
    mpris.playing = playing;
    mpris.publish_changes(old_status, changes);
}

pub(super) fn settings_changed(audio: &DesktopAudio, command: &str) {
    if audio.mpris.server.is_some() {
        return;
    }
    let property = match command {
        "volume" => Property::Volume(audio.volume.into()),
        "repeat" => Property::LoopStatus(loop_status(audio.repeat)),
        "shuffle" => Property::Shuffle(audio.shuffle),
        _ => return,
    };
    audio.mpris.send(Event::Changed(vec![property]));
}

#[derive(Deserialize)]
pub(crate) struct Track {
    id: String,
    title: String,
    artist: String,
    album: String,
    duration_seconds: Option<u32>,
    cover_art_id: Option<String>,
}

pub(super) fn set_metadata(
    audio: &mut DesktopAudio,
    handle: u64,
    payload: serde_json::Value,
) -> Result<(), String> {
    let track: Track = serde_json::from_value(payload).map_err(|error| error.to_string())?;
    if audio.mpris.server.is_some()
        || handle != audio.client_handle
        || audio.track_id() != Some(&track.id)
    {
        return Ok(());
    }

    audio.mpris.apply_metadata(handle, track);
    audio.mpris.publish_metadata();
    Ok(())
}

#[tauri::command]
pub(crate) fn desktop_sync_server_playback<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    handle: u64,
    playback: Option<RemotePlaybackState>,
    track: Option<Track>,
    on_command: Option<JavaScriptChannelId>,
    seeked: bool,
) -> Result<(), String> {
    let state = webview.state::<DesktopState>();
    let mut registry = state
        .0
        .lock()
        .map_err(|_| "desktop native registry lock poisoned".to_string())?;
    if registry.clients.contains_key(&handle) {
        sync_server(
            &mut registry.audio,
            handle,
            playback,
            track,
            on_command.map(|id| id.channel_on(webview.clone())),
            seeked,
        );
    }
    Ok(())
}

struct Settings {
    volume: f32,
    repeat: bool,
    shuffle: bool,
}

fn settings(audio: &DesktopAudio) -> Settings {
    match &audio.mpris.server {
        Some(server) => Settings {
            volume: server.state.volume,
            repeat: server.state.repeat,
            shuffle: server.state.shuffle,
        },
        None => Settings {
            volume: audio.volume,
            repeat: audio.repeat,
            shuffle: audio.shuffle,
        },
    }
}

pub(super) fn leave_server(audio: &mut DesktopAudio) {
    if audio.mpris.server.is_some() {
        sync_server(audio, audio.client_handle, None, None, None, false);
    }
}

fn sync_server(
    audio: &mut DesktopAudio,
    handle: u64,
    playback: Option<RemotePlaybackState>,
    track: Option<Track>,
    on_command: Option<Channel<Command>>,
    seeked: bool,
) {
    // Only the first snapshot carries a channel. Late polls cannot reselect the server.
    let commands = match on_command {
        Some(commands) if audio.player.is_none() && !audio.loading => commands,
        None if audio.client_handle == handle => {
            let Some(server) = &audio.mpris.server else {
                return;
            };
            server.commands.clone()
        }
        _ => return,
    };
    let old_status = audio.mpris.status();
    let old_settings = settings(audio);
    let mut changes = Vec::new();
    if audio
        .mpris
        .update_server_metadata(handle, playback.as_ref(), track)
    {
        changes.push(Property::Metadata(audio.mpris.metadata.clone()));
    }
    audio.client_handle = handle;
    audio.mpris.server = playback.map(|state| ServerPlayback {
        state,
        commands,
        updated: Instant::now(),
    });
    let current = settings(audio);
    if old_settings.volume != current.volume {
        changes.push(Property::Volume(current.volume.into()));
    }
    if old_settings.repeat != current.repeat {
        changes.push(Property::LoopStatus(loop_status(current.repeat)));
    }
    if old_settings.shuffle != current.shuffle {
        changes.push(Property::Shuffle(current.shuffle));
    }
    audio.mpris.publish_changes(old_status, changes);
    if seeked && let Some(server) = &audio.mpris.server {
        audio.mpris.seeked(server.position());
    }
}

// The player bar may fetch the thumbnail before or after the metadata arrives.
pub(crate) fn cover_available(state: &DesktopState, handle: u64, id: &str) {
    if let Ok(registry) = state.0.lock() {
        let audio = &registry.audio;
        if audio.client_handle == handle
            && audio.mpris.cover_id.as_deref() == Some(id)
            && audio.mpris.image.is_none()
        {
            audio.mpris.send(Event::Cover(handle, id.to_owned()));
        }
    }
}

async fn publish_cover(state: &DesktopState, handle: u64, id: &str) {
    let Ok(client) = state.client(handle) else {
        return;
    };
    let Some(image) = cover::thumbnail(&client.remote_id().to_string(), id).await else {
        return;
    };
    let Ok(url) = tauri::Url::from_file_path(image.path()) else {
        return;
    };
    let Ok(mut registry) = state.0.lock() else {
        return;
    };
    let audio = &mut registry.audio;
    if audio.client_handle == handle
        && audio.mpris.cover_id.as_deref() == Some(id)
        && audio.mpris.image.is_none()
    {
        audio.mpris.image = Some(image);
        audio.mpris.metadata.set_art_url(Some(url.to_string()));
        audio.mpris.publish_metadata();
    }
}

pub(crate) fn start(state: DesktopState) {
    tauri::async_runtime::spawn(async move {
        if let Err(error) = serve(state).await {
            log::warn!("MPRIS unavailable: {error}");
        }
    });
}

async fn serve(state: DesktopState) -> zbus::Result<()> {
    let server = Server::new("iroh-fm", state.clone()).await?;
    let (events, mut receiver) = mpsc::unbounded_channel();
    state.with_audio(|audio| {
        audio.mpris.events = Some(events);
        sync(audio);
    })?;
    while let Some(event) = receiver.recv().await {
        match event {
            Event::Changed(properties) => server.properties_changed(properties).await?,
            Event::Seeked(position) => server.emit(Signal::Seeked { position }).await?,
            Event::RequestMetadata(channel, index) => {
                if let Err(error) = channel.send(index) {
                    log::warn!("MPRIS metadata request failed: {error}");
                }
            }
            Event::Cover(handle, id) => publish_cover(&state, handle, &id).await,
        }
    }
    Ok(())
}

impl DesktopState {
    fn with_audio<T>(&self, action: impl FnOnce(&mut DesktopAudio) -> T) -> fdo::Result<T> {
        let mut registry = self
            .0
            .lock()
            .map_err(|_| fdo::Error::Failed("desktop native registry lock poisoned".into()))?;
        let audio = &mut registry.audio;
        super::sync(audio);
        Ok(action(audio))
    }

    async fn skip(&self, next: bool) -> fdo::Result<()> {
        let Some((handle, queue, index, paused)) = self.with_audio(|audio| {
            if let Some(server) = &audio.mpris.server {
                server.send(if next {
                    Command::Next
                } else {
                    Command::Previous
                })?;
                return Ok(None);
            }
            if audio.track_id().is_none() {
                return Ok(None);
            }
            Ok::<_, fdo::Error>(Some((
                audio.client_handle,
                audio.queue.clone(),
                audio.adjacent(next).map_err(fdo::Error::Failed)?,
                !audio.playing(),
            )))
        })??
        else {
            return Ok(());
        };
        // MPRIS requires Sync futures, but the iroh download is only Send.
        tokio::spawn(super::start(
            self.clone(),
            handle,
            queue,
            index,
            Duration::ZERO,
            paused,
        ))
        .await
        .map_err(|error| fdo::Error::Failed(error.to_string()))?
        .map_err(fdo::Error::Failed)
    }

    fn set_paused(&self, paused: Option<bool>) -> fdo::Result<()> {
        self.with_audio(|audio| {
            if let Some(server) = &audio.mpris.server {
                return server.send(Command::Pause(paused.unwrap_or(server.state.playing)));
            }
            audio.set_paused(paused.unwrap_or_else(|| audio.playing()));
            sync(audio);
            Ok(())
        })?
    }

    fn control(&self, command: Command, local: impl FnOnce(&mut DesktopAudio)) -> fdo::Result<()> {
        self.with_audio(|audio| {
            if let Some(server) = &audio.mpris.server {
                return server.send(command);
            }
            local(audio);
            Ok(())
        })?
    }

    fn active(&self) -> fdo::Result<bool> {
        self.with_audio(|audio| audio.mpris.status() != PlaybackStatus::Stopped)
    }
}

fn position(audio: &DesktopAudio) -> Time {
    time(match &audio.mpris.server {
        Some(server) => server.position(),
        None => audio.position(),
    })
}

fn seek(audio: &DesktopAudio, position: Duration) -> fdo::Result<()> {
    if let Some(server) = &audio.mpris.server {
        return server.send(Command::Seek(position.as_secs_f64()));
    }
    audio.seek(position).map_err(fdo::Error::Failed)
}

impl RootInterface for DesktopState {
    async fn raise(&self) -> fdo::Result<()> {
        Ok(())
    }
    async fn quit(&self) -> fdo::Result<()> {
        Ok(())
    }
    async fn can_quit(&self) -> fdo::Result<bool> {
        Ok(false)
    }
    async fn fullscreen(&self) -> fdo::Result<bool> {
        Ok(false)
    }
    async fn set_fullscreen(&self, _: bool) -> zbus::Result<()> {
        Ok(())
    }
    async fn can_set_fullscreen(&self) -> fdo::Result<bool> {
        Ok(false)
    }
    async fn can_raise(&self) -> fdo::Result<bool> {
        Ok(false)
    }
    async fn has_track_list(&self) -> fdo::Result<bool> {
        Ok(false)
    }
    async fn identity(&self) -> fdo::Result<String> {
        Ok("iroh-fm".into())
    }
    async fn desktop_entry(&self) -> fdo::Result<String> {
        Ok("iroh-fm".into())
    }
    async fn supported_uri_schemes(&self) -> fdo::Result<Vec<String>> {
        Ok(vec![])
    }
    async fn supported_mime_types(&self) -> fdo::Result<Vec<String>> {
        Ok(vec![])
    }
}

impl PlayerInterface for DesktopState {
    async fn next(&self) -> fdo::Result<()> {
        self.skip(true).await
    }
    async fn previous(&self) -> fdo::Result<()> {
        self.skip(false).await
    }
    async fn pause(&self) -> fdo::Result<()> {
        self.set_paused(Some(true))
    }
    async fn play_pause(&self) -> fdo::Result<()> {
        self.set_paused(None)
    }
    async fn play(&self) -> fdo::Result<()> {
        self.set_paused(Some(false))
    }
    async fn stop(&self) -> fdo::Result<()> {
        self.control(Command::Stop, super::close)
    }

    async fn seek(&self, offset: Time) -> fdo::Result<()> {
        let next = self.with_audio(|audio| {
            let position = position(audio)
                .as_micros()
                .saturating_add(offset.as_micros())
                .max(0);
            if audio
                .mpris
                .metadata
                .length()
                .is_some_and(|length| position > length.as_micros())
            {
                return Ok(true);
            }
            seek(audio, Duration::from_micros(position as u64)).map(|()| false)
        })??;
        if next {
            self.next().await?;
        }
        Ok(())
    }

    async fn set_position(&self, track_id: TrackId, position: Time) -> fdo::Result<()> {
        self.with_audio(|audio| {
            let metadata = &audio.mpris.metadata;
            if metadata.trackid().as_ref() != Some(&track_id)
                || position < Time::ZERO
                || metadata.length().is_some_and(|length| position >= length)
            {
                return Ok(());
            }
            seek(audio, Duration::from_micros(position.as_micros() as u64))
        })?
    }

    async fn open_uri(&self, _: String) -> fdo::Result<()> {
        Err(fdo::Error::NotSupported(
            "Only library tracks can be played".into(),
        ))
    }
    async fn playback_status(&self) -> fdo::Result<PlaybackStatus> {
        self.with_audio(|audio| audio.mpris.status())
    }
    async fn loop_status(&self) -> fdo::Result<LoopStatus> {
        self.with_audio(|audio| loop_status(settings(audio).repeat))
    }
    async fn set_loop_status(&self, status: LoopStatus) -> zbus::Result<()> {
        if status == LoopStatus::Playlist {
            return Err(fdo::Error::NotSupported("Only track repeat is available".into()).into());
        }
        let repeat = status == LoopStatus::Track;
        Ok(self.control(Command::Repeat(repeat), |audio| audio.repeat = repeat)?)
    }
    async fn rate(&self) -> fdo::Result<f64> {
        Ok(1.0)
    }
    async fn set_rate(&self, rate: f64) -> zbus::Result<()> {
        if rate == 0.0 {
            self.pause().await?;
        }
        Ok(())
    }
    async fn shuffle(&self) -> fdo::Result<bool> {
        self.with_audio(|audio| settings(audio).shuffle)
    }
    async fn set_shuffle(&self, shuffle: bool) -> zbus::Result<()> {
        Ok(self.control(Command::Shuffle(shuffle), |audio| audio.shuffle = shuffle)?)
    }
    async fn metadata(&self) -> fdo::Result<Metadata> {
        self.with_audio(|audio| audio.mpris.metadata.clone())
    }
    async fn volume(&self) -> fdo::Result<f64> {
        self.with_audio(|audio| settings(audio).volume.into())
    }
    async fn set_volume(&self, volume: f64) -> zbus::Result<()> {
        if !volume.is_finite() {
            return Err(fdo::Error::InvalidArgs("Volume must be finite".into()).into());
        }
        Ok(
            self.control(Command::Volume(volume.clamp(0.0, 1.0) as f32), |audio| {
                audio.set_volume(volume)
            })?,
        )
    }
    async fn position(&self) -> fdo::Result<Time> {
        self.with_audio(|audio| position(audio))
    }
    async fn minimum_rate(&self) -> fdo::Result<f64> {
        Ok(1.0)
    }
    async fn maximum_rate(&self) -> fdo::Result<f64> {
        Ok(1.0)
    }
    async fn can_go_next(&self) -> fdo::Result<bool> {
        self.active()
    }
    async fn can_go_previous(&self) -> fdo::Result<bool> {
        self.active()
    }
    async fn can_play(&self) -> fdo::Result<bool> {
        self.active()
    }
    async fn can_pause(&self) -> fdo::Result<bool> {
        self.active()
    }
    async fn can_seek(&self) -> fdo::Result<bool> {
        self.active()
    }
    async fn can_control(&self) -> fdo::Result<bool> {
        Ok(true)
    }
}

fn loop_status(repeat: bool) -> LoopStatus {
    if repeat {
        LoopStatus::Track
    } else {
        LoopStatus::None
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rodio::{Player, Source, source::SineWave};
    use serde_json::json;

    use super::*;

    fn track(id: &str) -> serde_json::Value {
        json!({
            "id": id, "title": "First Light", "artist": "Aurora Unit", "album": "Signals",
            "duration_seconds": 25, "cover_art_id": "cover-1",
        })
    }

    #[tokio::test]
    async fn follows_the_selected_server_and_routes_controls_until_handoff() {
        let state = DesktopState::default();
        let (events, mut updates) = mpsc::unbounded_channel();
        let (sender, mut commands) = mpsc::unbounded_channel();
        let channel = Channel::new(move |message| {
            sender
                .send(message.deserialize::<serde_json::Value>().unwrap())
                .unwrap();
            Ok(())
        });
        let mut playback = RemotePlaybackState {
            track_id: Some(protocol::TrackId("first/song".into())),
            queue: None,
            playing: true,
            position: 4.0,
            duration: 25.5,
            volume: 0.25,
            repeat: true,
            shuffle: true,
            error: None,
        };
        state
            .with_audio(|audio| {
                audio.mpris.events = Some(events);
                sync_server(
                    audio,
                    7,
                    Some(playback.clone()),
                    Some(serde_json::from_value(track("first/song")).unwrap()),
                    Some(channel),
                    false,
                );
            })
            .unwrap();
        let metadata = state.metadata().await.unwrap();
        assert_eq!(metadata.title(), Some("First Light"));
        assert_eq!(metadata.artist().unwrap(), ["Aurora Unit"]);
        assert_eq!(metadata.length().unwrap().as_micros(), 25_500_000);
        let id = metadata.trackid().unwrap();
        assert!(matches!(updates.try_recv(), Ok(Event::Cover(7, cover)) if cover == "cover-1"));
        assert_eq!(
            state.playback_status().await.unwrap(),
            PlaybackStatus::Playing
        );
        assert!(state.can_play().await.unwrap() && state.can_pause().await.unwrap());
        assert!(state.can_seek().await.unwrap() && state.can_go_next().await.unwrap());
        assert_eq!(state.volume().await.unwrap(), 0.25);
        assert_eq!(state.loop_status().await.unwrap(), LoopStatus::Track);
        assert!(state.shuffle().await.unwrap());
        state.play_pause().await.unwrap();
        assert_eq!(commands.try_recv().unwrap(), json!({"Pause": true}));

        playback.playing = false;
        state
            .with_audio(|audio| sync_server(audio, 7, Some(playback.clone()), None, None, false))
            .unwrap();
        assert_eq!(
            state.playback_status().await.unwrap(),
            PlaybackStatus::Paused
        );
        assert_eq!(state.metadata().await.unwrap(), metadata);
        assert_eq!(state.position().await.unwrap(), Time::from_secs(4));
        state.seek(Time::from_secs(2)).await.unwrap();
        state
            .set_position(TrackId::NO_TRACK, Time::from_secs(2))
            .await
            .unwrap();
        state.set_position(id, Time::from_secs(3)).await.unwrap();
        state.set_volume(0.75).await.unwrap();
        state.set_loop_status(LoopStatus::None).await.unwrap();
        state.set_shuffle(false).await.unwrap();
        state.play().await.unwrap();
        state.next().await.unwrap();
        state.previous().await.unwrap();
        state.stop().await.unwrap();
        for expected in [
            json!({"Seek":6.0}),
            json!({"Seek":3.0}),
            json!({"Volume":0.75}),
            json!({"Repeat":false}),
            json!({"Shuffle":false}),
            json!({"Pause":false}),
            json!("Next"),
            json!("Previous"),
            json!("Stop"),
        ] {
            assert_eq!(commands.try_recv().unwrap(), expected);
        }

        while updates.try_recv().is_ok() {}
        playback.position = 3.0;
        state
            .with_audio(|audio| sync_server(audio, 7, Some(playback.clone()), None, None, true))
            .unwrap();
        assert!(
            matches!(updates.try_recv(), Ok(Event::Seeked(position)) if position == Time::from_secs(3))
        );
        assert!(updates.try_recv().is_err());

        playback.track_id = None;
        state
            .with_audio(|audio| sync_server(audio, 7, Some(playback.clone()), None, None, false))
            .unwrap();
        assert_eq!(
            state.playback_status().await.unwrap(),
            PlaybackStatus::Stopped
        );
        assert_eq!(state.metadata().await.unwrap(), Metadata::new());
        assert!(!state.can_play().await.unwrap());

        playback.track_id = Some(protocol::TrackId("second".into()));
        state
            .with_audio(|audio| {
                sync_server(audio, 7, Some(playback.clone()), None, None, false);
                assert_eq!(audio.mpris.status(), PlaybackStatus::Paused);
                leave_server(audio);
                sync_server(audio, 7, Some(playback), None, None, false);
            })
            .unwrap();
        assert_eq!(
            state.playback_status().await.unwrap(),
            PlaybackStatus::Stopped
        );
        assert_eq!(state.metadata().await.unwrap(), Metadata::new());
        assert_eq!(state.volume().await.unwrap(), 0.5);
        assert_eq!(state.loop_status().await.unwrap(), LoopStatus::None);
        assert!(!state.shuffle().await.unwrap());
        state.play().await.unwrap();
        assert!(commands.try_recv().is_err());
    }

    #[tokio::test]
    async fn follows_rodio_across_pause_automatic_advance_and_stop() {
        let state = DesktopState::default();
        let (events, mut updates) = mpsc::unbounded_channel();
        let (player, mut output) = Player::new();
        player.append(SineWave::new(440.0).take_duration(Duration::from_millis(5)));
        player.append(SineWave::new(220.0));
        state
            .with_audio(|audio| {
                audio.mpris.events = Some(events);
                audio.player = Some(Arc::new(player));
                audio.client_handle = 7;
                audio.queue.ids = vec!["first/song".into(), "second".into()];
                audio.queue.on_metadata = Some(tauri::ipc::Channel::new(|_| Ok(())));
                audio.active.extend([0, 1]);
            })
            .unwrap();

        assert_eq!(
            state.playback_status().await.unwrap(),
            PlaybackStatus::Playing
        );
        assert!(matches!(
            updates.try_recv(),
            Ok(Event::RequestMetadata(_, 0))
        ));
        assert!(matches!(updates.try_recv(), Ok(Event::Changed(properties))
            if properties.iter().any(|property| matches!(property, Property::PlaybackStatus(PlaybackStatus::Playing)))
            && !properties.iter().any(|property| matches!(property, Property::Metadata(_)))));
        state
            .with_audio(|audio| set_metadata(audio, 7, track("first/song")).unwrap())
            .unwrap();
        let metadata = state.metadata().await.unwrap();
        assert_eq!(metadata.artist().unwrap(), ["Aurora Unit"]);
        assert_eq!(metadata.title(), Some("First Light"));
        assert_eq!(metadata.album(), Some("Signals"));
        assert_eq!(metadata.length().unwrap().as_micros(), 25_000_000);
        let id = metadata.trackid().unwrap();

        state.pause().await.unwrap();
        state.pause().await.unwrap();
        assert_eq!(
            state.playback_status().await.unwrap(),
            PlaybackStatus::Paused
        );
        assert_eq!(state.metadata().await.unwrap(), metadata);
        state.play_pause().await.unwrap();
        assert_eq!(
            state.playback_status().await.unwrap(),
            PlaybackStatus::Playing
        );
        while updates.try_recv().is_ok() {}

        output.by_ref().take(1_000).for_each(drop);
        let second = state.metadata().await.unwrap();
        assert_ne!(second.trackid().unwrap(), id);
        assert!(matches!(
            updates.try_recv(),
            Ok(Event::RequestMetadata(_, 1))
        ));
        state
            .with_audio(|audio| {
                set_metadata(audio, 7, track("first/song")).unwrap();
                set_metadata(audio, 6, track("second")).unwrap();
            })
            .unwrap();
        assert!(updates.try_recv().is_err());
        assert_eq!(state.metadata().await.unwrap(), second);

        state.stop().await.unwrap();
        assert_eq!(
            state.playback_status().await.unwrap(),
            PlaybackStatus::Stopped
        );
        assert_eq!(state.metadata().await.unwrap(), Metadata::new());
        assert!(!state.can_seek().await.unwrap());
    }

    #[tokio::test]
    async fn ignores_stale_or_out_of_range_absolute_seeks() {
        let state = DesktopState::default();
        let (events, mut updates) = mpsc::unbounded_channel();
        let (player, mut output) = Player::new();
        player.append(SineWave::new(440.0));
        state
            .with_audio(|audio| {
                audio.mpris.events = Some(events);
                audio.player = Some(Arc::new(player));
                audio.queue.ids.push("first".into());
                audio.active.push_back(0);
                sync(audio);
                set_metadata(audio, 0, track("first")).unwrap();
            })
            .unwrap();
        let id = state.metadata().await.unwrap().trackid().unwrap();
        while updates.try_recv().is_ok() {}
        let render = std::thread::spawn(move || {
            while output.next().is_some() {
                std::thread::yield_now();
            }
        });
        state
            .set_position(TrackId::NO_TRACK, Time::from_secs(2))
            .await
            .unwrap();
        state
            .set_position(id.clone(), Time::from_secs(-1))
            .await
            .unwrap();
        state
            .set_position(id.clone(), Time::from_secs(26))
            .await
            .unwrap();
        assert!(updates.try_recv().is_err());
        state.set_position(id, Time::from_secs(3)).await.unwrap();
        assert!(
            matches!(updates.try_recv(), Ok(Event::Seeked(position)) if position.as_micros() == 3_000_000)
        );
        state.stop().await.unwrap();
        render.join().unwrap();
    }
}
