use std::{
    collections::{HashMap, VecDeque},
    io::Cursor,
    sync::Arc,
    time::Duration,
};

use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player};
use serde::Serialize;
use serde_json::Value;
use tauri::{Manager, State};

use crate::{DesktopState, track};

#[cfg(target_os = "linux")]
pub(super) mod mpris;

const CROSSFADE: Duration = Duration::from_millis(1_500);
const CROSSFADE_STEPS: u32 = 30;
const QUEUE_MONITOR_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Clone, Default, Serialize)]
pub(super) struct DesktopTransfer {
    pub(super) received: u64,
    pub(super) total: u64,
    pub(super) active: bool,
    pub(super) cached: bool,
    #[serde(rename = "memoryCached")]
    pub(super) memory_cached: bool,
}

#[derive(Clone, Default)]
struct Queue {
    ids: Vec<String>,
    #[cfg(target_os = "linux")]
    on_metadata: Option<tauri::ipc::Channel<usize>>,
}

pub(super) struct DesktopAudio {
    device: Option<MixerDeviceSink>,
    player: Option<Arc<Player>>,
    pub(super) client_handle: u64,
    generation: u64,
    queue: Queue,
    active: VecDeque<usize>,
    prefetching: Option<usize>,
    loading: bool,
    volume: f32,
    repeat: bool,
    shuffle: bool,
    pub(super) transfers: HashMap<String, DesktopTransfer>,
    #[cfg(target_os = "linux")]
    mpris: mpris::Integration,
}

impl Default for DesktopAudio {
    fn default() -> Self {
        Self {
            device: None,
            player: None,
            client_handle: 0,
            generation: 0,
            queue: Queue::default(),
            active: VecDeque::new(),
            prefetching: None,
            loading: false,
            volume: 0.5,
            repeat: false,
            shuffle: false,
            transfers: HashMap::new(),
            #[cfg(target_os = "linux")]
            mpris: mpris::Integration::default(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DesktopPlayerState {
    generation: u64,
    track_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    queue: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    current_index: Option<usize>,
    playing: bool,
    loading: bool,
    position: f64,
    duration: f64,
    repeat: bool,
    shuffle: bool,
    volume: f32,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    transfers: HashMap<String, DesktopTransfer>,
}

fn decoder(bytes: Vec<u8>) -> Result<Decoder<Cursor<Vec<u8>>>, String> {
    let byte_len = bytes.len() as u64;
    Decoder::builder()
        .with_data(Cursor::new(bytes))
        .with_byte_len(byte_len)
        .with_seekable(true)
        .with_coarse_seek(true)
        .build()
        .map_err(|error| error.to_string())
}

fn sync_active(active: &mut VecDeque<usize>, remaining: usize) {
    while active.len() > remaining {
        active.pop_front();
    }
}

fn sync(audio: &mut DesktopAudio) {
    let remaining = audio.player.as_ref().map_or(0, |player| player.len());
    sync_active(&mut audio.active, remaining);
    #[cfg(target_os = "linux")]
    mpris::sync(audio);
}

pub(super) fn close(audio: &mut DesktopAudio) {
    #[cfg(target_os = "linux")]
    mpris::leave_server(audio);
    audio.generation = audio.generation.saturating_add(1);
    if let Some(player) = audio.player.take() {
        player.stop();
    }
    // Drop the CPAL stream after the player so ALSA/PipeWire sees an orderly
    // disconnect. A later play request will open a completely new device.
    audio.device.take();
    audio.active.clear();
    audio.queue = Queue::default();
    audio.prefetching = None;
    audio.loading = false;
    sync(audio);
}

pub(super) fn close_native(state: &DesktopState) {
    if let Ok(mut registry) = state.0.lock() {
        close(&mut registry.audio);
    }
}

impl DesktopAudio {
    fn track_id(&self) -> Option<&String> {
        self.active
            .front()
            .and_then(|index| self.queue.ids.get(*index))
    }

    fn playing(&self) -> bool {
        self.player
            .as_ref()
            .is_some_and(|player| !player.is_paused() && !player.empty())
    }

    fn position(&self) -> Duration {
        self.player
            .as_ref()
            .map_or(Duration::ZERO, |player| player.get_pos())
    }

    fn adjacent(&self, next: bool) -> Result<usize, String> {
        let len = self.queue.ids.len();
        if len == 0 {
            return Err("desktop playback queue is empty".to_string());
        }
        let current = self.active.front().copied().unwrap_or(0);
        Ok((current + if next { 1 } else { len - 1 }) % len)
    }

    fn set_paused(&self, paused: bool) {
        if let Some(player) = &self.player {
            if paused {
                player.pause();
            } else {
                player.play();
            }
        }
    }

    fn seek(&self, position: Duration) -> Result<(), String> {
        if let Some(player) = &self.player {
            player
                .try_seek(position)
                .map_err(|error| error.to_string())?;
            #[cfg(target_os = "linux")]
            self.mpris.seeked(position);
        }
        Ok(())
    }

    fn set_volume(&mut self, value: f64) {
        self.volume = value.clamp(0.0, 1.0) as f32;
        if let Some(player) = &self.player {
            player.set_volume(self.volume);
        }
    }
}

fn snapshot(
    audio: &mut DesktopAudio,
    include_queue: bool,
    drain_completed_transfers: bool,
) -> DesktopPlayerState {
    sync(audio);
    let current_index = audio.active.front().copied().unwrap_or(0);
    let transfers = audio.transfers.clone();
    if drain_completed_transfers {
        // Active transfers remain available to progress polls. A completed
        // transfer is a one-shot notification and must not grow every later state.
        audio.transfers.retain(|_, transfer| transfer.active);
    }
    DesktopPlayerState {
        generation: audio.generation,
        track_id: audio.track_id().cloned(),
        queue: include_queue.then(|| audio.queue.ids.clone()),
        current_index: include_queue.then_some(current_index),
        playing: audio.playing(),
        loading: audio.loading,
        position: audio.position().as_secs_f64(),
        duration: 0.0,
        repeat: audio.repeat,
        shuffle: audio.shuffle,
        volume: audio.volume,
        transfers,
    }
}

fn next_prefetch_index(audio: &DesktopAudio) -> Option<usize> {
    if audio.queue.ids.len() < 2 || audio.active.len() >= 2 || audio.prefetching.is_some() {
        return None;
    }
    let current = audio.active.front().copied()?;
    let next = (current + 1) % audio.queue.ids.len();
    (!audio.active.contains(&next)).then_some(next)
}

fn schedule_prefetch(state: DesktopState, client_handle: u64) {
    let scheduled = {
        let mut registry = match state.0.lock() {
            Ok(registry) => registry,
            Err(_) => return,
        };
        let audio = &mut registry.audio;
        sync(audio);
        let Some(next) = next_prefetch_index(audio) else {
            return;
        };
        audio.prefetching = Some(next);
        (
            audio.generation,
            next,
            audio.queue.ids[next].clone(),
            registry.clients.get(&client_handle).cloned(),
        )
    };
    let (generation, index, track_id, Some(client)) = scheduled else {
        return;
    };
    tauri::async_runtime::spawn(async move {
        let result = track::download(state.clone(), client, track_id.clone())
            .await
            .and_then(decoder);
        let mut registry = match state.0.lock() {
            Ok(registry) => registry,
            Err(_) => return,
        };
        let audio = &mut registry.audio;
        if audio.generation != generation || audio.prefetching != Some(index) {
            return;
        }
        audio.prefetching = None;
        match result {
            Ok(source) => {
                if let Some(player) = &audio.player {
                    player.append(source);
                    audio.active.push_back(index);
                    log::info!("desktop player queued track_id={track_id}");
                }
            }
            Err(error) => log::warn!("desktop player prefetch failed track_id={track_id}: {error}"),
        }
    });
}

fn monitor_queue(state: DesktopState, client_handle: u64, generation: u64) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(QUEUE_MONITOR_INTERVAL).await;
            let running = {
                let mut registry = match state.0.lock() {
                    Ok(registry) => registry,
                    Err(_) => return,
                };
                let audio = &mut registry.audio;
                if audio.generation != generation {
                    false
                } else {
                    sync(audio);
                    audio.player.is_some() && !audio.queue.ids.is_empty()
                }
            };
            if !running {
                return;
            }
            schedule_prefetch(state.clone(), client_handle);
        }
    });
}

async fn start(
    state: DesktopState,
    client_handle: u64,
    queue: Queue,
    selected: usize,
    position: Duration,
    paused: bool,
) -> Result<(), String> {
    let (generation, client, track_id) = {
        let mut registry = state
            .0
            .lock()
            .map_err(|_| "desktop native registry lock poisoned".to_string())?;
        let client = registry
            .clients
            .get(&client_handle)
            .cloned()
            .ok_or_else(|| "desktop client is closed".to_string())?;
        let audio = &mut registry.audio;
        #[cfg(target_os = "linux")]
        mpris::leave_server(audio);
        audio.generation = audio.generation.saturating_add(1);
        audio.client_handle = client_handle;
        audio.queue = queue;
        audio.active.clear();
        audio.prefetching = None;
        audio.loading = true;
        let track_id = audio
            .queue
            .ids
            .get(selected)
            .cloned()
            .ok_or_else(|| "selected track is not in the desktop queue".to_string())?;
        (audio.generation, client, track_id)
    };
    let source = track::download(state.clone(), client, track_id.clone())
        .await
        .and_then(decoder)?;
    let (outgoing, incoming) = {
        let mut registry = state
            .0
            .lock()
            .map_err(|_| "desktop native registry lock poisoned".to_string())?;
        let audio = &mut registry.audio;
        if audio.generation != generation {
            return Err("desktop playback request was replaced".to_string());
        }
        if audio.device.is_none() {
            audio.device =
                Some(DeviceSinkBuilder::open_default_sink().map_err(|error| {
                    format!("could not open the default audio device: {error}")
                })?);
        }
        let player = Arc::new(Player::connect_new(
            audio.device.as_ref().expect("device exists").mixer(),
        ));
        player.set_volume(if audio.player.is_some() {
            0.0
        } else {
            audio.volume
        });
        player.pause();
        player.append(source);
        if !position.is_zero() {
            player
                .try_seek(position)
                .map_err(|error| error.to_string())?;
        }
        if !paused {
            player.play();
        }
        let outgoing = audio.player.replace(player.clone());
        audio.active.push_back(selected);
        audio.loading = false;
        log::info!("desktop player started track_id={track_id}");
        sync(audio);
        (outgoing, player)
    };
    if let Some(outgoing) = outgoing {
        let fade_state = state.clone();
        tauri::async_runtime::spawn(async move {
            for step in 1..=CROSSFADE_STEPS {
                tokio::time::sleep(CROSSFADE / CROSSFADE_STEPS).await;
                let target = {
                    let Ok(registry) = fade_state.0.lock() else {
                        return;
                    };
                    if registry.audio.generation != generation {
                        outgoing.stop();
                        return;
                    }
                    registry.audio.volume
                };
                let progress = step as f32 / CROSSFADE_STEPS as f32;
                outgoing.set_volume(target * (1.0 - progress));
                incoming.set_volume(target * progress);
            }
            outgoing.stop();
            log::info!("desktop player crossfade complete");
        });
    }
    schedule_prefetch(state.clone(), client_handle);
    monitor_queue(state, client_handle, generation);
    Ok(())
}

#[tauri::command]
pub(super) async fn desktop_play<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    handle: u64,
    track_id: String,
    queue: Vec<String>,
    position: Option<f64>,
    paused: Option<bool>,
    on_metadata: Option<tauri::ipc::JavaScriptChannelId>,
) -> Result<DesktopPlayerState, String> {
    let state = webview.state::<DesktopState>();
    #[cfg(not(target_os = "linux"))]
    let _ = on_metadata;
    let selected = queue
        .iter()
        .position(|id| id == &track_id)
        .ok_or_else(|| "selected track is not in the desktop queue".to_string())?;
    let position = Duration::try_from_secs_f64(position.unwrap_or_default())
        .map_err(|_| "invalid playback position".to_string())?;
    start(
        (*state).clone(),
        handle,
        Queue {
            ids: queue,
            #[cfg(target_os = "linux")]
            on_metadata: on_metadata.map(|id| id.channel_on(webview.clone())),
        },
        selected,
        position,
        paused.unwrap_or(false),
    )
    .await?;
    desktop_player_state(state, handle, Some(true)).await
}

#[tauri::command]
pub(super) async fn desktop_player_state(
    state: State<'_, DesktopState>,
    handle: u64,
    include_queue: Option<bool>,
) -> Result<DesktopPlayerState, String> {
    let result = {
        let mut registry = state
            .0
            .lock()
            .map_err(|_| "desktop native registry lock poisoned".to_string())?;
        snapshot(&mut registry.audio, include_queue.unwrap_or(false), true)
    };
    let _ = handle;
    Ok(result)
}

#[tauri::command]
pub(super) fn desktop_cache_progress(
    state: State<'_, DesktopState>,
    track_id: String,
) -> Result<DesktopTransfer, String> {
    Ok(state
        .0
        .lock()
        .map_err(|_| "desktop native registry lock poisoned".to_string())?
        .audio
        .transfers
        .get(&track_id)
        .cloned()
        .unwrap_or_default())
}

#[tauri::command]
pub(super) async fn desktop_player_command(
    state: State<'_, DesktopState>,
    handle: u64,
    command: String,
    payload: Value,
) -> Result<DesktopPlayerState, String> {
    let switch = {
        let mut registry = state
            .0
            .lock()
            .map_err(|_| "desktop native registry lock poisoned".to_string())?;
        let audio = &mut registry.audio;
        sync(audio);
        let switch = match command.as_str() {
            #[cfg(target_os = "linux")]
            "metadata" => {
                mpris::set_metadata(audio, handle, payload)?;
                None
            }
            "next" | "previous" => Some((audio.adjacent(command == "next")?, audio.queue.clone())),
            "toggle" => {
                audio.set_paused(audio.playing());
                None
            }
            "seek" => {
                audio.seek(
                    Duration::try_from_secs_f64(
                        payload
                            .get("seconds")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0)
                            .max(0.0),
                    )
                    .map_err(|_| "invalid playback position".to_string())?,
                )?;
                None
            }
            "volume" => {
                audio.set_volume(payload.get("value").and_then(Value::as_f64).unwrap_or(0.5));
                None
            }
            "repeat" => {
                audio.repeat = payload
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                None
            }
            "shuffle" => {
                audio.shuffle = payload
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                None
            }
            "stop" => {
                // Invalidate pending downloads and crossfades before handing
                // the speakers to a different output.
                close(audio);
                None
            }
            _ => return Err(format!("unsupported desktop player command: {command}")),
        };
        #[cfg(target_os = "linux")]
        mpris::settings_changed(audio, &command);
        switch
    };
    if let Some((selected, queue)) = switch {
        start(
            (*state).clone(),
            handle,
            queue,
            selected,
            Duration::ZERO,
            false,
        )
        .await?;
        return desktop_player_state(state, handle, Some(true)).await;
    }
    let mut registry = state
        .0
        .lock()
        .map_err(|_| "desktop native registry lock poisoned".to_string())?;
    Ok(snapshot(&mut registry.audio, false, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_state_omits_queue_and_drains_completed_transfers() {
        let mut audio = DesktopAudio {
            queue: Queue {
                ids: vec!["first".into(), "second".into()],
                ..Queue::default()
            },
            transfers: HashMap::from([
                (
                    "first".into(),
                    DesktopTransfer {
                        received: 10,
                        total: 10,
                        active: false,
                        cached: true,
                        memory_cached: false,
                    },
                ),
                (
                    "second".into(),
                    DesktopTransfer {
                        received: 5,
                        total: 10,
                        active: true,
                        cached: false,
                        memory_cached: false,
                    },
                ),
            ]),
            ..DesktopAudio::default()
        };

        let compact = snapshot(&mut audio, false, true);
        assert!(compact.queue.is_none());
        assert!(compact.current_index.is_none());
        assert_eq!(compact.transfers.len(), 2);
        assert!(!audio.transfers.contains_key("first"));
        assert!(audio.transfers.contains_key("second"));

        let full = snapshot(&mut audio, true, false);
        assert_eq!(full.queue.as_deref(), Some(audio.queue.ids.as_slice()));
        assert!(full.current_index.is_some());
    }

    #[test]
    fn completed_sources_advance_the_active_queue() {
        let mut active = VecDeque::from([3, 4, 5]);

        sync_active(&mut active, 2);
        assert_eq!(active, VecDeque::from([4, 5]));

        sync_active(&mut active, 1);
        assert_eq!(active, VecDeque::from([5]));
    }

    #[test]
    fn automatic_advance_opens_another_prefetch_slot() {
        let mut audio = DesktopAudio {
            queue: Queue {
                ids: vec!["first".into(), "second".into(), "third".into()],
                ..Queue::default()
            },
            active: VecDeque::from([0, 1]),
            ..DesktopAudio::default()
        };

        assert_eq!(next_prefetch_index(&audio), None);
        sync_active(&mut audio.active, 1);
        assert_eq!(next_prefetch_index(&audio), Some(2));
    }
}
