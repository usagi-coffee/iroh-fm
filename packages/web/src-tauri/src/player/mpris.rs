use std::time::Duration;

use mpris_server::{
    LoopStatus, Metadata, PlaybackStatus, PlayerInterface, Property, RootInterface, Server, Signal,
    Time, TrackId,
    zbus::{self, fdo},
};
use serde::Deserialize;
use tokio::sync::mpsc;

use super::DesktopAudio;
use crate::{DesktopState, cover};

enum Event {
    Changed(Vec<Property>),
    Seeked(Time),
    RequestMetadata(tauri::ipc::Channel<usize>, usize),
    Cover(u64, String),
}

#[derive(Default)]
pub(super) struct Integration {
    events: Option<mpsc::UnboundedSender<Event>>,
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
        if self.current.is_none() {
            PlaybackStatus::Stopped
        } else if self.playing {
            PlaybackStatus::Playing
        } else {
            PlaybackStatus::Paused
        }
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
    if audio.mpris.events.is_none() {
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
    if mpris.current.is_some() != current.is_some() {
        let active = current.is_some();
        changes.extend([
            Property::CanPlay(active),
            Property::CanPause(active),
            Property::CanGoNext(active),
            Property::CanGoPrevious(active),
            Property::CanSeek(active),
        ]);
    }
    if mpris.current != current {
        mpris.current = current;
        mpris.image = None;
        mpris.cover_id = None;
        mpris.metadata = Metadata::new();
        if let Some((generation, index)) = current {
            let path = format!("/fm/iroh/desktop/track/{generation}/{index}");
            mpris
                .metadata
                .set_trackid(Some(TrackId::try_from(path).expect("numeric track path")));
        }
        // A track ID alone would briefly blank every --follow subscriber.
        if let (Some((_, index)), Some(channel)) = (current, &audio.queue.on_metadata) {
            mpris.send(Event::RequestMetadata(channel.clone(), index));
        } else {
            changes.push(Property::Metadata(mpris.metadata.clone()));
        }
    }
    mpris.playing = playing;
    if mpris.status() != old_status {
        changes.push(Property::PlaybackStatus(mpris.status()));
    }
    if !changes.is_empty() {
        mpris.send(Event::Changed(changes));
    }
}

pub(super) fn settings_changed(audio: &DesktopAudio, command: &str) {
    let property = match command {
        "volume" => Property::Volume(audio.volume.into()),
        "repeat" => Property::LoopStatus(loop_status(audio.repeat)),
        "shuffle" => Property::Shuffle(audio.shuffle),
        _ => return,
    };
    audio.mpris.send(Event::Changed(vec![property]));
}

#[derive(Deserialize)]
struct Track {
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
    if handle != audio.client_handle || audio.track_id() != Some(&track.id) {
        return Ok(());
    }

    let mpris = &mut audio.mpris;
    mpris.metadata.set_title(Some(track.title));
    mpris.metadata.set_artist(Some([track.artist]));
    mpris.metadata.set_album(Some(track.album));
    mpris.metadata.set_length(
        track
            .duration_seconds
            .map(|seconds| Time::from_secs(seconds.into())),
    );
    mpris.publish_metadata();
    mpris.cover_id = track.cover_art_id;
    if let Some(id) = &mpris.cover_id {
        mpris.send(Event::Cover(handle, id.clone()));
    }
    Ok(())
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
            audio.track_id()?;
            Some((
                audio.client_handle,
                audio.queue.clone(),
                audio.adjacent(next).ok()?,
                !audio.playing(),
            ))
        })?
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
            audio.set_paused(paused.unwrap_or_else(|| audio.playing()));
            sync(audio);
        })
    }

    fn active(&self) -> fdo::Result<bool> {
        self.with_audio(|audio| audio.track_id().is_some())
    }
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
        self.with_audio(super::close)
    }

    async fn seek(&self, offset: Time) -> fdo::Result<()> {
        let next = self
            .with_audio(|audio| {
                let position = time(audio.position())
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
                audio
                    .seek(Duration::from_micros(position as u64))
                    .map(|()| false)
            })?
            .map_err(fdo::Error::Failed)?;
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
            audio.seek(Duration::from_micros(position.as_micros() as u64))
        })?
        .map_err(fdo::Error::Failed)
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
        self.with_audio(|audio| loop_status(audio.repeat))
    }
    async fn set_loop_status(&self, status: LoopStatus) -> zbus::Result<()> {
        if status == LoopStatus::Playlist {
            return Err(fdo::Error::NotSupported("Only track repeat is available".into()).into());
        }
        Ok(self.with_audio(|audio| audio.repeat = status == LoopStatus::Track)?)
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
        self.with_audio(|audio| audio.shuffle)
    }
    async fn set_shuffle(&self, shuffle: bool) -> zbus::Result<()> {
        Ok(self.with_audio(|audio| audio.shuffle = shuffle)?)
    }
    async fn metadata(&self) -> fdo::Result<Metadata> {
        self.with_audio(|audio| audio.mpris.metadata.clone())
    }
    async fn volume(&self) -> fdo::Result<f64> {
        self.with_audio(|audio| f64::from(audio.volume))
    }
    async fn set_volume(&self, volume: f64) -> zbus::Result<()> {
        if !volume.is_finite() {
            return Err(fdo::Error::InvalidArgs("Volume must be finite".into()).into());
        }
        Ok(self.with_audio(|audio| audio.set_volume(volume))?)
    }
    async fn position(&self) -> fdo::Result<Time> {
        self.with_audio(|audio| time(audio.position()))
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
