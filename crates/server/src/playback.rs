use std::fs::File;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock, mpsc};
use std::time::{Duration, Instant};

use protocol::{RemotePlaybackCommand as Command, RemotePlaybackState, TrackId};
use rodio::{
    Decoder, DeviceSinkBuilder, DeviceTrait, MixerDeviceSink, Player, Source,
    cpal::{self, traits::HostTrait},
    mixer::Mixer,
};

use crate::{Error, LibraryIndex, RemoteOutput, Result};

type Request = (Command, mpsc::SyncSender<Result<RemotePlaybackState>>);

enum Start {
    Play { paused: bool },
    Seek,
}

impl RemoteOutput {
    fn open(&self, disconnected: Arc<AtomicBool>) -> Result<MixerDeviceSink> {
        let callback = stream_error_callback(disconnected);
        let open_device = |device| {
            DeviceSinkBuilder::from_device(device)?
                .with_error_callback(callback.clone())
                .open_sink_or_fallback()
        };
        let (sink, name) = match self {
            Self::Default => {
                let sink = DeviceSinkBuilder::from_default_device()
                    .and_then(|builder| builder.with_error_callback(callback.clone()).open_stream())
                    .or_else(|original_error| {
                        cpal::default_host()
                            .output_devices()
                            .ok()
                            .and_then(|devices| {
                                devices
                                    .filter(|device| {
                                        device.description().is_ok_and(|desc| {
                                            desc.driver().is_some_and(|driver| driver != "null")
                                        })
                                    })
                                    .find_map(|device| open_device(device).ok())
                            })
                            .ok_or(original_error)
                    });
                (sink, "default")
            }
            Self::Named(name) => {
                let device = named_output(name)?;
                #[cfg(target_os = "linux")]
                let sink = DeviceSinkBuilder::default()
                    .with_device(device.clone())
                    .with_channels(2.try_into().unwrap())
                    .with_sample_format(cpal::SampleFormat::I32)
                    .with_sample_rate(48_000.try_into().unwrap())
                    // CPAL uses two ALSA periods, each 50 ms at 48 kHz.
                    .with_buffer_size(cpal::BufferSize::Fixed(2400))
                    .with_error_callback(callback.clone())
                    .open_stream()
                    .or_else(|_| open_device(device));
                #[cfg(not(target_os = "linux"))]
                let sink = open_device(device);
                (sink, name.as_str())
            }
        };
        let mut sink = sink.map_err(|error| {
            Error::InvalidRequest(format!(
                "Could not open server audio output {name:?}: {error}"
            ))
        })?;
        sink.log_on_drop(false);
        Ok(sink)
    }
}

fn stream_error_callback(disconnected: Arc<AtomicBool>) -> impl FnMut(cpal::Error) + Clone {
    move |error| {
        // The backend can report the same poll failure continuously until the stream is dropped.
        if !matches!(
            error.kind(),
            cpal::ErrorKind::Xrun
                | cpal::ErrorKind::DeviceChanged
                | cpal::ErrorKind::RealtimeDenied
        ) {
            disconnected.store(true, Ordering::Relaxed);
        }
    }
}

fn named_output(name: &str) -> Result<cpal::Device> {
    let devices = cpal::default_host().devices().map_err(|error| {
        Error::InvalidRequest(format!("Could not enumerate server audio outputs: {error}"))
    })?;
    let mut matched = None;
    let mut ambiguous = false;
    for device in devices {
        // The native ID (e.g. an ALSA PCM name) disambiguates identical display names.
        let by_id = device
            .id()
            .is_ok_and(|id| id.id() == name || id.to_string() == name);
        if !by_id && !device.description().is_ok_and(|desc| desc.name() == name) {
            continue;
        }
        // Checking stream configurations can open a device; only probe matching candidates.
        if !device.supports_output() {
            continue;
        }
        if by_id {
            return Ok(device);
        }
        ambiguous |= matched.replace(device).is_some();
    }
    if ambiguous {
        return Err(Error::InvalidRequest(format!(
            "Several server audio outputs are named {name:?}; use the device ID instead"
        )));
    }
    matched.ok_or_else(|| Error::InvalidRequest(format!("Server audio output {name:?} not found")))
}

/// All peers control the same queue and device. The audio thread owns both and
/// advances the queue even when no controller is connected.
pub(crate) struct RemotePlayer(mpsc::SyncSender<Request>);

impl RemotePlayer {
    pub(crate) fn new(
        root: PathBuf,
        library: Arc<RwLock<LibraryIndex>>,
        output: RemoteOutput,
    ) -> Result<Self> {
        let (send, receive) = mpsc::sync_channel(32);
        std::thread::Builder::new()
            .name("server-playback".into())
            .spawn(move || {
                let mut playback = Playback::new(root, library, |disconnected| {
                    let device = output.open(disconnected)?;
                    Ok((device.mixer().clone(), device))
                });
                playback.run(receive);
            })?;
        Ok(Self(send))
    }

    pub(crate) fn command(&self, command: Command) -> Result<RemotePlaybackState> {
        let (reply, result) = mpsc::sync_channel(1);
        self.0.try_send((command, reply)).map_err(|error| {
            Error::InvalidRequest(format!("Server player unavailable: {error}"))
        })?;
        result
            .recv()
            .map_err(|_| Error::InvalidRequest("Server player stopped".into()))?
    }
}

struct Playback<F, D> {
    root: PathBuf,
    library: Arc<RwLock<LibraryIndex>>,
    open_output: F,
    output: Option<(Mixer, D)>,
    player: Option<Player>,
    disconnected: Arc<AtomicBool>,
    position_base: Duration,
    observed_position: Duration,
    last_progress: Instant,
    reconnect: Option<(Duration, bool)>,
    queue: Vec<TrackId>,
    index: usize,
    duration: Duration,
    volume: f32,
    repeat: bool,
    shuffle: bool,
    error: Option<String>,
}

impl<D, F: FnMut(Arc<AtomicBool>) -> Result<(Mixer, D)>> Playback<F, D> {
    fn new(root: PathBuf, library: Arc<RwLock<LibraryIndex>>, open_output: F) -> Self {
        Self {
            root,
            library,
            open_output,
            output: None,
            player: None,
            disconnected: Arc::default(),
            position_base: Duration::ZERO,
            observed_position: Duration::ZERO,
            last_progress: Instant::now(),
            reconnect: None,
            queue: Vec::new(),
            index: 0,
            duration: Duration::ZERO,
            volume: 0.5,
            repeat: false,
            shuffle: false,
            error: None,
        }
    }

    fn run(&mut self, requests: mpsc::Receiver<Request>) {
        loop {
            let request = if self.reconnect.is_some() || self.player.is_some() {
                match requests.recv_timeout(Duration::from_millis(100)) {
                    Ok(request) => Some(request),
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                }
            } else {
                let Ok(request) = requests.recv() else { return };
                Some(request)
            };
            self.recover_output();
            if self.player.as_ref().is_some_and(Player::empty)
                && let Err(error) = self.advance(false, self.repeat)
            {
                self.stop();
                self.error = Some(error.to_string());
            }
            if let Some((command, reply)) = request {
                let _ = reply.send(self.command(command));
            }
        }
    }

    // A disconnected device can stop consuming samples without ending the track.
    // Keep the queue and retry even after the controller disconnects.
    fn recover_output(&mut self) {
        if let Some(player) = &self.player {
            let position = self.position_base + player.get_pos();
            if !self.disconnected.load(Ordering::Relaxed) {
                if player.is_paused() || player.empty() || position != self.observed_position {
                    self.observed_position = position;
                    self.last_progress = Instant::now();
                    return;
                }
                if self.last_progress.elapsed() < Duration::from_secs(2) {
                    return;
                }
            }
            self.reconnect = Some((position, player.is_paused()));
            self.player.take();
            self.output.take();
        }
        if let Some((position, paused)) = self.reconnect
            && self.last_progress.elapsed() >= Duration::from_secs(1)
            && let Some(id) = self.queue.get(self.index).cloned()
        {
            self.last_progress = Instant::now();
            if let Err(error) = self.start(&id, position.as_secs_f64(), Start::Play { paused }) {
                self.error = Some(error.to_string());
            }
        }
    }

    fn command(&mut self, command: Command) -> Result<RemotePlaybackState> {
        match command {
            Command::State => {}
            Command::Play { if_idle: true, .. }
                if self.player.is_some() || self.reconnect.is_some() => {}
            Command::Play {
                queue,
                index,
                position,
                paused,
                ..
            } => {
                let id = queue
                    .get(index)
                    .ok_or_else(|| Error::InvalidRequest("Invalid playback queue index".into()))?;
                {
                    let library = self.library.read().expect("library lock poisoned");
                    if let Some(missing) = queue.iter().find(|id| !library.tracks.contains_key(id))
                    {
                        return Err(Error::NotFound("track", missing.0.clone()));
                    }
                }
                self.start(id, position, Start::Play { paused })?;
                self.queue = queue;
                self.index = index;
            }
            Command::Pause(paused) => {
                if let Some((_, pending_pause)) = &mut self.reconnect {
                    *pending_pause = paused;
                }
                self.last_progress = Instant::now();
                if let Some(player) = &self.player {
                    if paused {
                        player.pause()
                    } else if player.is_paused() {
                        let position = self.position_base + player.get_pos();
                        self.start(
                            &self.queue[self.index].clone(),
                            position.as_secs_f64(),
                            Start::Play { paused: false },
                        )?;
                    }
                }
            }
            Command::Seek(seconds) => {
                let position = seek_position(seconds, self.duration)?;
                if let Some((pending_position, _)) = &mut self.reconnect {
                    *pending_position = position;
                } else if self.player.is_some() {
                    self.start(
                        &self.queue[self.index].clone(),
                        position.as_secs_f64(),
                        Start::Seek,
                    )?;
                }
            }
            Command::Volume(volume) => {
                if !(0.0..=1.0).contains(&volume) {
                    return Err(Error::InvalidRequest(
                        "Volume must be between 0 and 1".into(),
                    ));
                }
                self.volume = volume;
                if let Some(player) = &self.player {
                    player.set_volume(volume);
                }
            }
            Command::Next => self.advance(false, false)?,
            Command::Previous => self.advance(true, false)?,
            Command::Repeat(enabled) => self.repeat = enabled,
            Command::Shuffle(enabled) => self.shuffle = enabled,
            Command::Stop => self.stop(),
            Command::TakeQueue => {
                let mut state = self.state();
                state.queue = Some(std::mem::take(&mut self.queue));
                self.stop();
                return Ok(state);
            }
        }
        Ok(self.state())
    }

    fn state(&self) -> RemotePlaybackState {
        RemotePlaybackState {
            track_id: self.queue.get(self.index).cloned(),
            queue: None,
            playing: self
                .player
                .as_ref()
                .is_some_and(|p| !p.is_paused() && !p.empty()),
            duration: self.duration.as_secs_f64(),
            position: self
                .player
                .as_ref()
                .map(|p| self.position_base + p.get_pos())
                .or_else(|| self.reconnect.map(|(position, _)| position))
                .unwrap_or_default()
                .as_secs_f64(),
            volume: self.volume,
            repeat: self.repeat,
            shuffle: self.shuffle,
            error: self.error.clone(),
        }
    }

    fn start(&mut self, id: &TrackId, seconds: f64, start: Start) -> Result<()> {
        let (path, duration) = {
            let library = self.library.read().expect("library lock poisoned");
            let track = library
                .tracks
                .get(id)
                .ok_or_else(|| Error::NotFound("track", id.0.clone()))?;
            (
                self.root.join(&track.relative_path),
                track.duration_seconds.unwrap_or(0),
            )
        };
        let mut source = Decoder::try_from(File::open(path)?)
            .map_err(|e| Error::InvalidRequest(format!("Could not decode server track: {e}")))?;
        let duration = source
            .total_duration()
            .unwrap_or(Duration::from_secs(duration.into()));
        let position = seek_position(seconds, duration)?;
        // Seeking on Player waits for the audio callback, which may have disappeared.
        if !position.is_zero() {
            source
                .try_seek(position)
                .map_err(|e| Error::InvalidRequest(e.to_string()))?;
        }
        let paused = match start {
            Start::Seek => self.player.as_ref().is_some_and(Player::is_paused),
            Start::Play { paused } => {
                // A USB sink can keep consuming samples silently. Release it before
                // reopening, retaining the old position for recovery if open fails.
                if let Some(player) = self.player.take() {
                    self.reconnect =
                        Some((self.position_base + player.get_pos(), player.is_paused()));
                    player.stop();
                }
                self.output.take();
                paused
            }
        };
        let output = match &mut self.output {
            Some(output) => output,
            None => {
                self.disconnected = Arc::default();
                self.output
                    .insert((self.open_output)(self.disconnected.clone())?)
            }
        };
        let player = Player::connect_new(&output.0);
        player.pause();
        player.set_volume(self.volume);
        player.append(source);
        if let Some(previous) = self.player.take() {
            previous.stop();
        }
        if !paused {
            player.play();
        }
        self.position_base = position;
        self.observed_position = position;
        self.last_progress = Instant::now();
        self.reconnect = None;
        self.player = Some(player);
        self.duration = duration;
        self.error = None;
        Ok(())
    }

    fn advance(&mut self, previous: bool, repeat_current: bool) -> Result<()> {
        let len = self.queue.len();
        if len == 0 {
            return Ok(());
        }
        let offset = if repeat_current {
            0
        } else if self.shuffle && len > 1 {
            rand::random_range(1..len)
        } else if previous {
            len - 1
        } else {
            1
        };
        let index = (self.index + offset) % len;
        self.start(
            &self.queue[index].clone(),
            0.0,
            Start::Play { paused: false },
        )?;
        self.index = index;
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(player) = self.player.take() {
            player.stop();
        }
        self.output.take();
        self.reconnect = None;
        self.queue.clear();
        self.index = 0;
        self.duration = Duration::ZERO;
        self.error = None;
    }
}

fn seek_position(seconds: f64, duration: Duration) -> Result<Duration> {
    let position = Duration::try_from_secs_f64(seconds)
        .map_err(|_| Error::InvalidRequest("Invalid playback position".into()))?;
    Ok(if duration.is_zero() {
        position
    } else {
        position.min(duration)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poll_errors_request_output_recovery() {
        let disconnected = Arc::new(AtomicBool::new(false));
        let mut callback = stream_error_callback(disconnected.clone());
        for kind in [
            cpal::ErrorKind::Xrun,
            cpal::ErrorKind::DeviceChanged,
            cpal::ErrorKind::RealtimeDenied,
        ] {
            callback(kind.into());
            assert!(!disconnected.load(Ordering::Relaxed));
        }
        callback(cpal::ErrorKind::BackendError.into());
        assert!(disconnected.load(Ordering::Relaxed));
    }
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    // Two seconds of mono PCM. Opposite signs distinguish the tracks at the mixer.
    fn wav(sample: i16) -> Vec<u8> {
        let data = sample.to_le_bytes().repeat(16_000);
        let size = data.len() as u32;
        [
            &b"RIFF"[..],
            &(36 + size).to_le_bytes(),
            b"WAVEfmt ",
            &16_u32.to_le_bytes(),
            &1_u16.to_le_bytes(),
            &1_u16.to_le_bytes(),
            &8000_u32.to_le_bytes(),
            &16000_u32.to_le_bytes(),
            &2_u16.to_le_bytes(),
            &16_u16.to_le_bytes(),
            b"data",
            &size.to_le_bytes(),
            &data,
        ]
        .concat()
    }

    #[test]
    fn reopens_a_stalled_output_without_a_controller() {
        let root = std::env::temp_dir().join(format!("iroh-fm-replug-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("song.wav"), wav(1000)).unwrap();
        let library = crate::scan_music_dir(&root).unwrap();
        let track = library.tracks.keys().next().unwrap().clone();
        let (opened, outputs) = mpsc::channel();
        let mut attempts = 0;
        let mut playback = Playback::new(root.clone(), Arc::new(RwLock::new(library)), move |_| {
            attempts += 1;
            if attempts == 2 {
                return Err(Error::InvalidRequest("device unplugged".into()));
            }
            let (mixer, samples) =
                rodio::mixer::mixer(1.try_into().unwrap(), 8000.try_into().unwrap());
            opened.send(samples).unwrap();
            Ok((mixer, ()))
        });
        let (send, receive) = mpsc::sync_channel(1);
        let worker = std::thread::spawn(move || playback.run(receive));
        let remote = RemotePlayer(send);
        remote
            .command(Command::Play {
                queue: vec![track],
                index: 0,
                position: 0.0,
                paused: false,
                if_idle: false,
            })
            .unwrap();
        let mut stalled = outputs.recv().unwrap();
        stalled.by_ref().take(2000).for_each(drop);
        let before = remote.command(Command::State).unwrap().position;
        assert!(before > 0.0);
        let mut restored = outputs
            .recv_timeout(Duration::from_secs(8))
            .expect("output was never reopened");
        assert!(remote.command(Command::State).unwrap().position >= before);
        assert!(restored.by_ref().take(256).any(|s| s > 0.0));
        drop(remote);
        worker.join().unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn server_mixes_library_files_at_the_requested_volume_and_advances_without_a_controller() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("iroh-fm-mixer-{}-{nanos}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("first.wav"), wav(16_384)).unwrap();
        fs::write(root.join("second.wav"), wav(-16_384)).unwrap();
        let library = crate::scan_music_dir(&root).unwrap();
        let id = |name| {
            library
                .tracks
                .values()
                .find(|t| t.relative_path == std::path::Path::new(name))
                .unwrap()
                .id
                .clone()
        };
        let queue = vec![id("first.wav"), id("second.wav")];
        let (opened, outputs) = mpsc::channel();
        let mut playback = Playback::new(root.clone(), Arc::new(RwLock::new(library)), move |_| {
            let (mixer, samples) =
                rodio::mixer::mixer(1.try_into().unwrap(), 8000.try_into().unwrap());
            opened.send(samples).unwrap();
            Ok((mixer, ()))
        });
        let (send, receive) = mpsc::sync_channel(1);
        let worker = std::thread::spawn(move || playback.run(receive));
        let remote = RemotePlayer(send);
        let play = |queue| Command::Play {
            queue,
            index: 0,
            position: 0.0,
            paused: false,
            if_idle: false,
        };

        assert!(
            remote
                .command(play(vec![TrackId("../first.wav".into())]))
                .is_err()
        );
        assert!(remote.command(Command::Volume(1.1)).is_err());
        remote.command(Command::Volume(0.25)).unwrap();
        let started = remote.command(play(queue.clone())).unwrap();
        let mut samples = outputs.try_recv().unwrap();
        assert_eq!(started.track_id.as_ref(), queue.first());
        assert!(started.playing);
        let joined = remote
            .command(Command::Play {
                queue: queue.clone(),
                index: 1,
                position: 0.0,
                paused: true,
                if_idle: true,
            })
            .unwrap();
        assert_eq!(joined.track_id, started.track_id);
        assert!(joined.playing);
        assert!((samples.nth(256).unwrap() - 0.125).abs() < 0.001);
        remote.command(Command::Volume(0.0)).unwrap();
        assert_eq!(samples.nth(256), Some(0.0));
        remote.command(Command::Volume(1.0)).unwrap();
        assert!(!remote.command(Command::Pause(true)).unwrap().playing);
        assert_eq!(samples.nth(256), Some(0.0));
        let paused = remote.command(Command::State).unwrap();
        let resumed = remote.command(Command::Pause(false)).unwrap();
        assert!(resumed.playing);
        assert_eq!(resumed.position, paused.position);
        let mut samples = outputs.try_recv().expect("resume must reopen the output");
        assert!((samples.nth(256).unwrap() - 0.5).abs() < 0.001);
        remote.command(play(queue.clone())).unwrap();
        let mut samples = outputs.try_recv().expect("play must reopen the output");
        assert!((samples.nth(256).unwrap() - 0.5).abs() < 0.001);

        // Consume the remainder, then wait for the next track without sending
        // any RPC, just as a device would with the controller tab closed.
        samples.by_ref().take(16_000).for_each(drop);
        let mut next = outputs.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            remote.command(Command::State).unwrap().track_id.as_ref(),
            queue.last()
        );
        assert!(next.by_ref().take(256).any(|s| s < 0.0));
        assert_eq!(
            remote.command(Command::Previous).unwrap().track_id.as_ref(),
            queue.first()
        );
        outputs.try_recv().expect("previous must reopen the output");
        let taken = remote.command(Command::TakeQueue).unwrap();
        assert_eq!(taken.queue, Some(queue));
        assert!(taken.playing);
        assert!(remote.command(Command::State).unwrap().track_id.is_none());
        drop(remote);
        worker.join().unwrap();
        fs::remove_dir_all(root).unwrap();
    }
}
