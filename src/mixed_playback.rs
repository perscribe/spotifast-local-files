//! A local queue for collections containing files. Catalogue audio stays on
//! Soloist; the file decoder never joins Spotify Connect or streams a song.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use rand::seq::SliceRandom;
use serde_json::json;
use tokio::sync::{Mutex, watch};

use crate::api::{ApiError, PlayRequest, models::*};
use crate::backend::{ApiRequest, ApiResponse, RemoteAction};
use crate::mixed_queue::{Queue as PlayQueue, Repeat};
use crate::player::{EngineConfig, FilePlayer, LocalState, Playback};
use crate::soloist::Client;

/// Upcoming rows a queue read reports; the panel shows no more than this.
const QUEUE_SHOWN: usize = 100;

#[derive(Clone, Default)]
pub(crate) struct Controller(
    Arc<Mutex<Option<Playing>>>,
    Arc<AtomicU64>,
    Arc<tokio::sync::Notify>,
);

pub(crate) struct Start<'a> {
    pub items: Vec<PlayableItem>,
    pub request: &'a PlayRequest,
    pub shuffle: bool,
    pub config: &'a EngineConfig,
    pub soloist: Client,
    pub cancelled: watch::Receiver<u64>,
    pub notify: Arc<dyn Fn(Option<String>) + Send + Sync>,
    pub ticket: u64,
}

struct Playing {
    /// Identity of this live session, independent of newer prepared choices.
    ticket: u64,
    queue: PlayQueue<PlayableItem>,
    files: LocalDecoder,
    soloist: Client,
    context: Option<Context>,
    device: Device,
    shuffle: bool,
    playing: bool,
    position: u32,
    observed: Instant,
    started: Instant,
    confirmed: bool,
    last_poll: Instant,
    finished: bool,
    buffering: bool,
}

// Catalogue playback needs only Soloist. Keep the configuration, not a second
// audio player, until a file actually starts, and release it on handoff.
struct LocalDecoder {
    config: EngineConfig,
    player: Option<FilePlayer>,
}

impl LocalDecoder {
    fn new(config: &EngineConfig) -> Self {
        Self {
            config: config.clone(),
            player: None,
        }
    }

    fn load(&mut self, uri: &str, position: u32, playing: bool) -> Result<()> {
        if self.player.is_none() {
            self.player = Some(FilePlayer::new(&self.config)?);
        }
        self.player
            .as_mut()
            .expect("initialized decoder")
            .load(uri, position, playing)
    }

    fn state(&self) -> LocalState {
        self.player
            .as_ref()
            .map(FilePlayer::state)
            .unwrap_or_default()
    }

    fn ended(&mut self) -> bool {
        self.player.as_mut().is_some_and(FilePlayer::ended)
    }

    fn play(&self) {
        if let Some(player) = &self.player {
            player.play();
        }
    }
    fn pause(&self) {
        if let Some(player) = &self.player {
            player.pause();
        }
    }
    fn seek(&self, position: u32) {
        if let Some(player) = &self.player {
            player.seek(position);
        }
    }
    fn volume(&mut self, volume: u16) {
        self.config.initial_volume = volume;
        if let Some(player) = &self.player {
            player.volume(volume);
        }
    }

    fn stop(&mut self) {
        self.player = None;
    }

    async fn stop_and_wait(&mut self, release: bool) -> Result<()> {
        if let Some(player) = &self.player {
            player.stop_and_wait().await?;
        }
        if release {
            self.stop();
        }
        Ok(())
    }
}

fn failure(error: anyhow::Error) -> ApiError {
    ApiError::Network(format!("{error:#}"))
}
fn local(item: &PlayableItem) -> bool {
    item.uri().starts_with("spotify:local:")
}

impl Controller {
    pub(crate) fn reserve(&self) -> u64 {
        let ticket = self.1.fetch_add(1, Ordering::SeqCst) + 1;
        self.2.notify_waiters();
        ticket
    }
    pub(crate) fn current(&self, ticket: u64) -> bool {
        self.1.load(Ordering::SeqCst) == ticket
    }

    /// Wake obsolete preparation immediately, including when a newer choice
    /// arrived before this future was polled. Register before the generation
    /// check so there is no lost notification between checking and waiting.
    pub(crate) async fn superseded(&self, ticket: u64) {
        loop {
            let changed = self.2.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if !self.current(ticket) {
                return;
            }
            changed.await;
        }
    }
    pub(crate) async fn stop(&self) -> bool {
        self.stop_reserved(None).await
    }

    pub(crate) async fn stop_reserved(&self, ticket: Option<u64>) -> bool {
        let mut guard = self.0.lock().await;
        if ticket.is_some_and(|ticket| !self.current(ticket)) {
            return false;
        }
        if let Some(mut session) = guard.take() {
            session.files.stop();
            if let Err(error) = session.restore_options().await {
                log::warn!("Could not restore Soloist playback options: {error}");
            }
            true
        } else {
            false
        }
    }

    pub(crate) async fn start(&self, start: Start<'_>) -> Result<()> {
        let Start {
            items,
            request,
            shuffle,
            config,
            soloist,
            mut cancelled,
            notify,
            ticket,
        } = start;
        anyhow::ensure!(
            self.current(ticket),
            "A newer playback choice replaced this request"
        );
        let start = request
            .offset_position
            .map(|index| index as usize)
            .or_else(|| {
                request
                    .offset_uri
                    .as_ref()
                    .and_then(|uri| items.iter().position(|item| item.uri() == uri))
            })
            .unwrap_or(0);
        let mut queue = PlayQueue::new(items, start).context("The selected song is unavailable")?;
        // Replacing a mixed queue keeps its decoder and user options. Tearing
        // it down here used to restore Soloist options, read them back, fetch
        // the queue again and rescan every file before every row click.
        let mut guard = self.0.lock().await;
        anyhow::ensure!(
            self.current(ticket),
            "A newer playback choice replaced this request"
        );
        let (state, manual, files) = if let Some(previous) = guard.take() {
            let state = previous.snapshot();
            (Some(state), previous.queue.into_manual(), previous.files)
        } else {
            (
                soloist.playback().await.ok(),
                soloist.manual_queue().await?,
                LocalDecoder::new(config),
            )
        };
        // Every play carries the listener's shuffle choice. Soloist's own
        // state can hold shuffle left over from another session; adopting it
        // turned Shuffle on by itself, and the app then saved that as chosen.
        // Like shuffle, the play names the listener's repeat mode; Soloist's
        // own state is often the repeat-one this controller left it in.
        let repeat = request
            .repeat
            .as_deref()
            .or_else(|| state.as_ref().map(|state| state.repeat_state.as_str()));
        queue.repeat = match repeat {
            Some("track") => Repeat::Track,
            Some("context") => Repeat::Context,
            _ => Repeat::Off,
        };
        // Keep manually queued occurrences before replacing Soloist's context.
        for item in manual {
            queue.add(item);
        }
        let mut device = soloist.device().context("Soloist is not verified")?;
        device.volume_percent = state
            .as_ref()
            .and_then(|state| state.device.as_ref())
            .and_then(|device| device.volume_percent)
            .or(device.volume_percent);
        let mut playing = Playing {
            ticket,
            queue,
            files,
            soloist,
            context: request.context_uri.as_ref().map(|uri| Context {
                uri: uri.clone(),
                kind: "playlist".into(),
            }),
            device,
            shuffle,
            playing: true,
            position: request.position_ms,
            observed: Instant::now(),
            started: Instant::now(),
            confirmed: false,
            last_poll: Instant::now() - Duration::from_secs(1),
            finished: false,
            buffering: false,
        };
        if shuffle {
            playing.shuffle(true);
            if let Some(upcoming) = &request.upcoming {
                playing.put_first(upcoming);
            }
        }
        if !self.current(ticket) {
            playing.files.stop();
            let _ = playing.restore_options().await;
            bail!("A newer playback choice replaced this request");
        }
        if let Err(error) = playing.start_current(request.position_ms).await {
            playing.files.stop();
            let _ = playing.restore_options().await;
            notify(Some(format!("Mixed playback could not start: {error:#}")));
            return Err(error);
        }
        *guard = Some(playing);
        drop(guard);
        let controller = self.clone();
        let notify_tick = Arc::clone(&notify);
        tokio::spawn(async move {
            let mut ticks = tokio::time::interval(Duration::from_millis(100));
            loop {
                tokio::select! {
                    _ = cancelled.changed() => {
                        let mut guard = controller.0.lock().await;
                        if guard.as_ref().is_some_and(|session| session.ticket == ticket)
                            && let Some(mut session) = guard.take() {
                            session.files.stop();
                            let _ = session.restore_options().await;
                        }
                        break;
                    }
                    _ = ticks.tick() => {}
                }
                let mut guard = controller.0.lock().await;
                let Some(session) = guard.as_mut() else {
                    break;
                };
                if session.ticket != ticket {
                    break;
                }
                match session.tick().await {
                    Ok(true) => notify_tick(None),
                    Ok(false) => {}
                    Err(error) => {
                        session.files.stop();
                        let _ = session.restore_options().await;
                        // Do not advance repeatedly on decoding/network failure.
                        session.playing = false;
                        *guard = None;
                        notify_tick(Some(format!("Mixed playback stopped: {error:#}")));
                        break;
                    }
                }
            }
        });
        notify(None);
        Ok(())
    }

    pub(crate) async fn dispatch(&self, request: &ApiRequest) -> Option<ApiResponse> {
        let mut guard = self.0.lock().await;
        let session = guard.as_mut()?;
        let target = match request {
            ApiRequest::Remote { device_id, .. }
            | ApiRequest::QueueJump { device_id, .. }
            | ApiRequest::AddToQueue { device_id, .. }
            | ApiRequest::AddManyToQueue { device_id, .. } => device_id.as_ref(),
            _ => None,
        };
        if target.is_some() && target != session.device.id.as_ref() {
            return None;
        }
        match request {
            ApiRequest::PlaybackState { seq } => Some(ApiResponse::PlaybackState {
                seq: *seq,
                result: Ok(Some(session.snapshot())),
            }),
            ApiRequest::Queue { seq } => Some(ApiResponse::Queue {
                seq: *seq,
                result: Ok(Queue {
                    currently_playing: Some(session.queue.current().clone()),
                    // Enough for the panel; copying a whole long playlist on
                    // every refresh cost memory and time for rows never shown.
                    queue: session
                        .queue
                        .upcoming()
                        .take(QUEUE_SHOWN)
                        .cloned()
                        .collect(),
                }),
            }),
            ApiRequest::QueueJump { index, uri, .. } => {
                let position = if session
                    .queue
                    .upcoming()
                    .nth(*index)
                    .is_some_and(|item| item.uri() == uri)
                {
                    Some(*index)
                } else {
                    session.queue.upcoming().position(|item| item.uri() == uri)
                };
                let result = async {
                    let position = position.context("The queue changed. Choose the song again.")?;
                    anyhow::ensure!(
                        session.queue.jump(position),
                        "The queue changed. Choose the song again."
                    );
                    session.playing = true;
                    session.start_current(0).await
                }
                .await
                .map_err(failure);
                Some(ApiResponse::Remote {
                    action: RemoteAction::Play,
                    result,
                })
            }
            ApiRequest::Remote {
                action,
                play: None,
                position_ms,
                percent,
                flag,
                repeat,
                ..
            } => {
                let result = session
                    .command(*action, *position_ms, *percent, *flag, repeat)
                    .await
                    .map_err(failure);
                Some(ApiResponse::Remote {
                    action: *action,
                    result,
                })
            }
            ApiRequest::AddToQueue {
                uri, item, label, ..
            } => {
                session.queue.add(prepared_item(uri, item.as_deref()));
                Some(ApiResponse::QueueAdded {
                    label: label.clone(),
                    result: Ok(()),
                })
            }
            ApiRequest::AddManyToQueue {
                request,
                uris,
                items,
                ..
            } => {
                for (index, uri) in uris.iter().enumerate() {
                    session.queue.add(prepared_item(
                        uri,
                        items.get(index).and_then(Option::as_ref),
                    ));
                }
                Some(ApiResponse::QueueBatchAdded {
                    request: *request,
                    added: uris.len(),
                    result: Ok(()),
                })
            }
            _ => None,
        }
    }
}

impl Playing {
    async fn restore_options(&self) -> Result<()> {
        self.soloist
            .control(json!({"command":"set_repeat_track", "enabled":false}))
            .await?;
        self.soloist.control(json!({"command":"set_repeat_context", "enabled":self.queue.repeat == Repeat::Context})).await?;
        if self.queue.repeat == Repeat::Track {
            self.soloist
                .control(json!({"command":"set_repeat_track", "enabled":true}))
                .await?;
        }
        self.soloist
            .control(json!({"command":"set_shuffle", "enabled":self.shuffle}))
            .await
    }

    fn position(&self) -> u32 {
        if self.playing && self.confirmed && !self.buffering {
            self.position.saturating_add(
                self.observed
                    .elapsed()
                    .as_millis()
                    .min(u128::from(u32::MAX)) as u32,
            )
        } else {
            self.position
        }
    }

    fn snapshot(&self) -> PlaybackState {
        PlaybackState {
            device: Some(self.device.clone()),
            context: self.context.clone(),
            repeat_state: match self.queue.repeat {
                Repeat::Off => "off",
                Repeat::Context => "context",
                Repeat::Track => "track",
            }
            .into(),
            shuffle_state: self.shuffle,
            progress_ms: Some(self.position()),
            is_playing: self.playing,
            item: Some(self.queue.current().clone()),
            ..PlaybackState::default()
        }
    }

    async fn start_current(&mut self, position: u32) -> Result<()> {
        let had_file_decoder = self.files.player.is_some();
        self.files
            .stop_and_wait(!local(self.queue.current()))
            .await?;
        self.finished = false;
        self.buffering = false;
        self.position = position;
        self.observed = Instant::now();
        self.started = Instant::now();
        self.confirmed = false;
        let uri = self.queue.current().uri().to_owned();
        if local(self.queue.current()) {
            if !had_file_decoder || self.soloist.playback().await?.is_playing {
                self.soloist.control(json!({"command":"pause"})).await?;
                // Acknowledgement means dispatched. Wait until Soloist is silent
                // before opening the file, avoiding overlapping audio on handoff.
                let deadline = Instant::now() + Duration::from_secs(5);
                while self.soloist.playback().await?.is_playing {
                    anyhow::ensure!(Instant::now() < deadline, "Soloist did not pause");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
            self.files.volume(
                u16::try_from(u32::from(self.device.volume_percent.unwrap_or(50)) * 65535 / 100)
                    .unwrap_or(u16::MAX),
            );
            self.files.load(&uri, position, self.playing)?;
        } else {
            self.soloist
                .control(json!({"command":"set_shuffle", "enabled":false}))
                .await?;
            let requested_at = Instant::now();
            self.soloist
                .control(json!({"command":"play", "uri":uri}))
                .await?;
            // Seek only after the requested item has replaced the old one.
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let (state, buffering) = self.soloist.playback_status().await?;
                if confirms_start(&state, buffering, &uri, requested_at.elapsed()) {
                    break;
                }
                anyhow::ensure!(
                    Instant::now() < deadline,
                    "Soloist did not start the selected song"
                );
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            // Apply these after the new context has loaded: a play command
            // can otherwise overwrite options and an early seek.
            self.soloist
                .control(json!({"command":"set_repeat_context", "enabled":false}))
                .await?;
            self.soloist
                .control(json!({"command":"set_repeat_track", "enabled":true}))
                .await?;
            if position > 0 {
                self.soloist
                    .control(json!({"command":"seek", "position_ms":position}))
                    .await?;
                loop {
                    let state = self.soloist.playback().await?;
                    if state
                        .progress_ms
                        .is_some_and(|actual| actual.abs_diff(position) < 1500)
                    {
                        break;
                    }
                    anyhow::ensure!(
                        Instant::now() < deadline,
                        "Soloist did not seek to the selected position"
                    );
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
            if !self.playing {
                self.soloist.control(json!({"command":"pause"})).await?;
            }
        }
        Ok(())
    }

    async fn advance(&mut self, natural: bool) -> Result<()> {
        if self.queue.advance(natural) {
            self.start_current(0).await
        } else {
            self.files.stop();
            self.soloist.control(json!({"command":"pause"})).await?;
            self.playing = false;
            self.finished = true;
            self.position = self.queue.current().duration_ms();
            self.observed = Instant::now();
            Ok(())
        }
    }

    async fn tick(&mut self) -> Result<bool> {
        if self.finished {
            return Ok(false);
        }
        if local(self.queue.current()) {
            let state = self.files.state();
            if let Some(error) = state.error {
                bail!("{error}");
            }
            if self.files.ended() {
                self.advance(true).await?;
                return Ok(true);
            }
            if state
                .track
                .as_ref()
                .is_some_and(|track| track.uri == self.queue.current().uri())
                && matches!(state.playback, Playback::Playing | Playback::Paused)
            {
                self.position = state.position_now();
                self.observed = Instant::now();
                self.confirmed = true;
            }
            if !self.confirmed && self.started.elapsed() > Duration::from_secs(15) {
                bail!("The local file could not start");
            }
            if self.last_poll.elapsed() >= Duration::from_millis(400) {
                self.last_poll = Instant::now();
                if self.soloist.playback().await?.is_playing {
                    bail!("Playback changed outside Spotifast; the local file has been stopped");
                }
            }
        } else {
            if self.last_poll.elapsed() < Duration::from_millis(200) {
                return Ok(false);
            }
            self.last_poll = Instant::now();
            let (state, buffering) = self.soloist.playback_status().await?;
            if state
                .device
                .as_ref()
                .is_some_and(|device| !device.is_active)
            {
                bail!("Playback moved to another device");
            }
            if state
                .item
                .as_ref()
                .is_some_and(|item| item.uri() == self.queue.current().uri())
            {
                let next_position = state.progress_ms.unwrap_or(0);
                let duration = self.queue.current().duration_ms();
                self.buffering = buffering;
                if buffering {
                    // Soloist resets to zero while buffering between repeats.
                    // Keep the preceding end position until audio resumes,
                    // and do not turn buffering into a user pause.
                    self.position = self.position.max(next_position);
                    self.observed = Instant::now();
                    return Ok(false);
                }
                let ended = self.confirmed
                    && self.playing
                    && state.is_playing
                    && soloist_boundary(self.position, next_position, duration);
                if ended && self.queue.repeat != Repeat::Track {
                    self.advance(true).await?;
                    return Ok(true);
                }
                if let Some(item) = state.item {
                    self.queue.update_current(item);
                }
                self.position = next_position;
                self.observed = Instant::now();
                self.playing = state.is_playing;
                self.confirmed = true;
            } else if self.confirmed {
                // Respect playback chosen in another client; do not fight it.
                bail!(
                    "Playback changed outside Spotifast; select the playlist again to resume its local queue"
                );
            }
        }
        Ok(false)
    }

    /// Moves these songs, in this order, to the front of the shuffled context
    /// after the current one: a restart shows the Next up it closed with.
    /// Songs the context lacks are skipped; each occurrence is used once.
    fn put_first(&mut self, uris: &[String]) {
        self.queue
            .put_first(uris, |item, uri| item.uri() == uri.as_str());
    }

    fn shuffle(&mut self, enabled: bool) {
        let mut order = self.queue.context_order();
        order.sort_unstable();
        if enabled {
            order.shuffle(&mut rand::rng());
            if let Some(index) = order
                .iter()
                .position(|index| *index == self.queue.current_index())
            {
                order.swap(0, index);
            }
        }
        if self.queue.reorder(order) {
            self.shuffle = enabled;
        }
    }

    async fn command(
        &mut self,
        action: RemoteAction,
        position: u32,
        percent: u8,
        flag: bool,
        repeat: &str,
    ) -> Result<()> {
        match action {
            RemoteAction::Next => self.advance(false).await?,
            RemoteAction::Previous => {
                if self.position() <= 3000 {
                    self.queue.previous();
                }
                self.start_current(0).await?;
            }
            RemoteAction::Play | RemoteAction::Pause => {
                let playing = action == RemoteAction::Play;
                if playing && self.finished {
                    self.playing = true;
                    return self.start_current(0).await;
                }
                self.position = self.position();
                self.observed = Instant::now();
                if local(self.queue.current()) {
                    if playing {
                        self.files.play();
                    } else {
                        self.files.pause();
                    }
                } else {
                    self.soloist
                        .control(json!({"command":if playing {"play"} else {"pause"}}))
                        .await?;
                }
                self.playing = playing;
            }
            RemoteAction::Seek => {
                if local(self.queue.current()) {
                    self.files.seek(position);
                } else {
                    self.soloist
                        .control(json!({"command":"seek", "position_ms":position}))
                        .await?;
                }
                self.position = position;
                self.observed = Instant::now();
            }
            RemoteAction::Volume { .. } => {
                self.soloist
                    .control(json!({"command":"set_volume", "volume":percent}))
                    .await?;
                self.files.volume((u32::from(percent) * 65535 / 100) as u16);
                self.device.volume_percent = Some(percent);
            }
            RemoteAction::Shuffle => self.shuffle(flag),
            RemoteAction::Repeat => {
                self.queue.repeat = match repeat {
                    "track" => Repeat::Track,
                    "context" => Repeat::Context,
                    _ => Repeat::Off,
                }
            }
        }
        Ok(())
    }
}

/// Metadata must describe this exact URI; a cache key alone is insufficient.
pub(crate) fn prepared_item(uri: &str, item: Option<&PlayableItem>) -> PlayableItem {
    item.filter(|item| item.uri() == uri)
        .cloned()
        .unwrap_or_else(|| item_from_uri(uri))
}

pub(crate) fn item_from_uri(uri: &str) -> PlayableItem {
    if let Some(id) = uri.strip_prefix("spotify:episode:") {
        return PlayableItem::Episode(Episode {
            id: id.into(),
            uri: uri.into(),
            name: uri.into(),
            ..Episode::default()
        });
    }
    let mut track = Track {
        uri: uri.into(),
        name: uri.into(),
        id: uri.strip_prefix("spotify:track:").map(str::to_owned),
        ..Track::default()
    };
    if let Ok(librespot_core::SpotifyUri::Local {
        artist,
        album_title,
        track_title,
        duration,
    }) = librespot_core::SpotifyUri::from_uri(uri)
    {
        track.name = track_title;
        track.duration_ms = duration.as_millis().min(u128::from(u32::MAX)) as u32;
        track.artists = vec![ArtistRef {
            name: artist,
            ..ArtistRef::default()
        }];
        track.album = Some(Album {
            name: album_title,
            ..Album::default()
        });
        track.is_local = true;
        crate::session_reads::normalize_local_track_labels(&mut track);
    }
    PlayableItem::Track(track)
}

/// A late acknowledgement can arrive after the first two seconds of audio.
/// Allow elapsed request time, but still reject an old same-song position and
/// buffering reports until the requested playback is actually observed.
fn confirms_start(state: &PlaybackState, buffering: bool, uri: &str, elapsed: Duration) -> bool {
    let latest = elapsed.as_millis().min(u128::from(u32::MAX)) as u32;
    !buffering
        && state.is_playing
        && state.item.as_ref().is_some_and(|item| item.uri() == uri)
        && state
            .progress_ms
            .is_some_and(|position| position <= latest.saturating_add(2000))
}

/// Only a fresh Soloist observation can end a song. Wall-clock interpolation
/// alone would skip a buffering song. Repeat-one protects the remote queue.
fn soloist_boundary(previous: u32, current: u32, duration: u32) -> bool {
    duration > 0
        && (current >= duration
            || (previous >= duration.saturating_sub(1500) && current < previous && current < 1500))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_start_confirmation_rejects_buffering_and_old_same_uri_positions() {
        let uri = "spotify:track:same";
        let mut state = PlaybackState {
            item: Some(item_from_uri(uri)),
            is_playing: true,
            progress_ms: Some(4500),
            ..Default::default()
        };
        assert!(confirms_start(&state, false, uri, Duration::from_secs(4)));
        assert!(!confirms_start(&state, true, uri, Duration::from_secs(4)));
        assert!(!confirms_start(
            &state,
            false,
            "spotify:track:other",
            Duration::from_secs(4)
        ));
        state.progress_ms = Some(90000);
        assert!(!confirms_start(&state, false, uri, Duration::from_secs(4)));
        state.progress_ms = Some(300);
        assert!(confirms_start(
            &state,
            false,
            uri,
            Duration::from_millis(400)
        ));
        state.is_playing = false;
        assert!(!confirms_start(&state, false, uri, Duration::from_secs(4)));
    }

    #[tokio::test]
    async fn replacing_mixed_playback_keeps_manual_queue_and_options_without_refetching() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let queue_reads = Arc::new(AtomicU64::new(0));
        let played = Arc::new(std::sync::Mutex::new(Vec::new()));
        let played_by_server = Arc::clone(&played);
        let observed = Arc::clone(&queue_reads);
        let server = tokio::spawn(async move {
            let mut uri = "spotify:track:initial".to_string();
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
                let command = socket.next().await.unwrap().unwrap();
                let command: serde_json::Value =
                    serde_json::from_str(command.to_text().unwrap()).unwrap();
                let response = match command["command"].as_str().unwrap() {
                    "get_state" => json!({"type":"playback_state", "is_active":true,
                        "status":"playing", "volume":50, "position":{"position_ms":if uri.starts_with("spotify:episode:") {2100} else {0}},
                        "item":{"entity_type":if uri.starts_with("spotify:episode:") {"episode"} else {"track"}, "uri":uri,
                            "decorations":{"identity":{"name":if uri.starts_with("spotify:episode:") {"Manual episode"} else {""}}, "playback":{"duration_ms":if uri.starts_with("spotify:episode:") {240000} else {180000}}}}}),
                    "get_queue" => {
                        observed.fetch_add(1, Ordering::SeqCst);
                        json!({"type":"queue_changed", "upcoming":[]})
                    }
                    "play" => {
                        uri = command["uri"].as_str().unwrap().to_string();
                        played_by_server.lock().unwrap().push(uri.clone());
                        if uri.starts_with("spotify:episode:") {
                            tokio::time::sleep(Duration::from_millis(2100)).await;
                        }
                        json!({"type":"command_result", "command":"play"})
                    }
                    other => json!({"type":"command_result", "command":other}),
                };
                socket
                    .send(Message::Text(response.to_string().into()))
                    .await
                    .unwrap();
            }
        });
        let soloist = Client::default();
        soloist.listening(Some(port));
        soloist.bind(Some(Device {
            id: Some("test".into()),
            ..Default::default()
        }));
        let config = crate::app::engine_config(
            &crate::paths::AppDirs {
                config: "test".into(),
                state: "test".into(),
                cache: "test".into(),
            },
            &crate::settings::Settings::default(),
            crate::settings::ProxyConfig::Off,
            crate::vis::AudioTap::new(),
            crate::eq::shared(),
        );
        let controller = Controller::default();
        let (_cancel, receiver) = watch::channel(0);
        let manual = PlayableItem::Track(Track {
            uri: "spotify:track:manual".into(),
            name: "Manual title".into(),
            duration_ms: 180000,
            artists: vec![ArtistRef {
                name: "Manual artist".into(),
                ..Default::default()
            }],
            ..Default::default()
        });
        let episode = PlayableItem::Episode(Episode {
            id: "manual".into(),
            uri: "spotify:episode:manual".into(),
            name: "Manual episode".into(),
            duration_ms: 240000,
            ..Default::default()
        });
        for uri in ["spotify:track:first", "spotify:track:second"] {
            controller
                .start(Start {
                    items: vec![item_from_uri(uri)],
                    request: &PlayRequest::default(),
                    shuffle: false,
                    config: &config,
                    soloist: soloist.clone(),
                    cancelled: receiver.clone(),
                    notify: Arc::new(|_| {}),
                    ticket: controller.reserve(),
                })
                .await
                .unwrap();
            let mut guard = controller.0.lock().await;
            let playing = guard.as_mut().unwrap();
            if uri.ends_with("first") {
                playing.queue.repeat = Repeat::Context;
                drop(guard);
                controller
                    .dispatch(&ApiRequest::AddToQueue {
                        uri: manual.uri().into(),
                        item: Some(Box::new(manual.clone())),
                        device_id: None,
                        label: manual.name().into(),
                    })
                    .await
                    .unwrap();
                controller
                    .dispatch(&ApiRequest::AddManyToQueue {
                        request: 1,
                        uris: vec![episode.uri().into(), manual.uri().into()],
                        items: vec![Some(episode.clone()), Some(manual.clone())],
                        device_id: None,
                    })
                    .await
                    .unwrap();
            } else {
                assert_eq!(playing.queue.repeat, Repeat::Context);
                assert_eq!(
                    playing.queue.upcoming().cloned().collect::<Vec<_>>(),
                    [manual.clone(), episode.clone(), manual.clone()]
                );
            }
        }
        let Some(ApiResponse::Queue {
            result: Ok(queue), ..
        }) = controller.dispatch(&ApiRequest::Queue { seq: 7 }).await
        else {
            panic!("missing mixed queue")
        };
        assert_eq!(
            queue.queue,
            [manual.clone(), episode.clone(), manual.clone()]
        );
        assert_eq!(
            prepared_item(episode.uri(), Some(&manual)),
            item_from_uri(episode.uri())
        );
        played.lock().unwrap().clear();
        let session_ticket = controller.0.lock().await.as_ref().unwrap().ticket;
        let abandoned_preparation = controller.reserve();
        let jump_ticket = controller.reserve();
        assert!(!controller.current(abandoned_preparation));
        assert!(controller.current(jump_ticket));
        assert_eq!(
            controller.0.lock().await.as_ref().unwrap().ticket,
            session_ticket
        );
        let Some(ApiResponse::Remote { result: Ok(()), .. }) = controller
            .dispatch(&ApiRequest::QueueJump {
                index: 1,
                uri: episode.uri().into(),
                device_id: Some("test".into()),
            })
            .await
        else {
            panic!("jump failed");
        };
        assert_eq!(
            *played.lock().unwrap(),
            [episode.uri()],
            "only the chosen occurrence starts audio"
        );
        let Some(ApiResponse::Queue {
            result: Ok(queue), ..
        }) = controller.dispatch(&ApiRequest::Queue { seq: 8 }).await
        else {
            panic!("missing mixed queue after jump");
        };
        assert_eq!(queue.currently_playing, Some(episode.clone()));
        assert_eq!(
            queue.queue.as_slice(),
            std::slice::from_ref(&manual),
            "metadata and remaining duplicate survive refresh"
        );
        let Some(ApiResponse::Remote { result: Err(_), .. }) = controller
            .dispatch(&ApiRequest::QueueJump {
                index: 99,
                uri: "spotify:track:missing".into(),
                device_id: Some("test".into()),
            })
            .await
        else {
            panic!("missing row should fail");
        };
        assert_eq!(
            played.lock().unwrap().len(),
            1,
            "a stale missing row starts no audio"
        );
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if controller.0.lock().await.as_ref().unwrap().confirmed {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the current session ticker survives a queue jump reservation");
        assert_eq!(queue_reads.load(Ordering::SeqCst), 1);
        assert!(!controller.stop_reserved(Some(1)).await);
        assert!(controller.0.lock().await.is_some());
        controller.reserve();
        controller.stop().await;
        server.abort();
    }

    /// Opt in with a running owned Soloist endpoint and a music folder.
    /// Temporarily mutes output, exercises real transports, then restores
    /// the previous song, position, volume, and paused/playing state.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires a signed-in Soloist and local music"]
    async fn live_soloist_and_file_handoffs() -> Result<()> {
        let port: u16 = std::env::var("SPOTIFAST_TEST_SOLOIST_PORT")?.parse()?;
        let folder = std::path::PathBuf::from(
            std::env::var_os("SPOTIFAST_TEST_LOCAL_FOLDER").context("local folder")?,
        );
        let soloist = Client::default();
        soloist.listening(Some(port));
        soloist.bind(Some(Device {
            id: Some("integration-test".into()),
            ..Device::default()
        }));
        let saved = soloist.playback().await?;
        let song = saved
            .item
            .clone()
            .context("select a Spotify song before testing")?;
        anyhow::ensure!(
            !local(&song) && song.duration_ms() > 10000,
            "test requires a catalogue song"
        );
        anyhow::ensure!(
            soloist.manual_queue().await?.is_empty(),
            "test requires an empty manual queue"
        );
        let lookup =
            librespot_playback::local_file::create_local_file_lookup(std::slice::from_ref(&folder));
        let mut uris: Vec<_> = lookup.iter().map(|(uri, _)| uri.to_uri()).collect();
        uris.sort();
        let file = uris
            .iter()
            .map(|uri| item_from_uri(uri))
            .find(|item| item.duration_ms() > 10000)
            .context("test music file")?;
        let config = EngineConfig {
            buffer_ms: crate::sink::DEFAULT_BUFFER_MS,
            tap: crate::vis::AudioTap::new(),
            eq: crate::eq::shared(),
            device_name: "Spotifast mixed playback test".into(),
            bitrate_kbps: 320,
            normalisation: false,
            autoplay: false,
            gapless: false,
            audio_device: None,
            initial_volume: 0,
            volume_dir: std::path::PathBuf::new(),
            audio_cache_dir: None,
            audio_cache_limit: None,
            proxy: crate::settings::ProxyConfig::Off,
            local_files: Some(folder),
        };
        let controller = Controller::default();
        let (_cancel, receiver) = watch::channel(0);
        let errors = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let reported = Arc::clone(&errors);
        let notify = Arc::new(move |error| {
            if let Some(error) = error {
                reported.lock().unwrap().push(error);
            }
        });
        async fn wait_for(controller: &Controller, uri: &str) -> Result<()> {
            tokio::time::timeout(Duration::from_secs(25), async {
                let mut last_report = Instant::now();
                loop {
                    let guard = controller.0.lock().await;
                    let state = guard.as_ref().context("mixed playback stopped")?;
                    if state.confirmed && state.queue.current().uri() == uri {
                        return Ok(());
                    }
                    if last_report.elapsed() >= Duration::from_secs(2) {
                        eprintln!("Waiting: local={} index={} confirmed={} playing={} position={} duration={} repeat={:?}",
                            local(state.queue.current()), state.queue.current_index(), state.confirmed, state.playing,
                            state.position(), state.queue.current().duration_ms(), state.queue.repeat);
                        last_report = Instant::now();
                    }
                    drop(guard);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .context("timed out waiting for handoff")?
        }
        let result: Result<()> = async {
            soloist
                .control(json!({"command":"set_shuffle", "enabled":false}))
                .await?;
            soloist
                .control(json!({"command":"set_volume", "volume":0}))
                .await?;
            let play = PlayRequest {
                position_ms: song.duration_ms() - 2500,
                ..PlayRequest::default()
            };
            controller
                .start(Start {
                    items: vec![song.clone(), file.clone(), song.clone(), file.clone()],
                    request: &play,
                    shuffle: false,
                    config: &config,
                    soloist: soloist.clone(),
                    cancelled: receiver,
                    notify,
                    ticket: controller.reserve(),
                })
                .await?;
            eprintln!("Started catalogue song near its end");
            wait_for(&controller, file.uri())
                .await
                .context("catalogue to local")?;
            eprintln!("Catalogue to local handoff confirmed");
            anyhow::ensure!(
                !soloist.playback().await?.is_playing,
                "Soloist overlaps local file"
            );
            {
                let mut guard = controller.0.lock().await;
                let state = guard.as_mut().context("mixed state")?;
                state
                    .command(RemoteAction::Pause, 0, 0, false, "off")
                    .await?;
                anyhow::ensure!(!state.snapshot().is_playing, "pause not reflected");
                state
                    .command(
                        RemoteAction::Seek,
                        file.duration_ms() - 1800,
                        0,
                        false,
                        "off",
                    )
                    .await?;
                state
                    .command(RemoteAction::Play, 0, 0, false, "off")
                    .await?;
            }
            wait_for(&controller, song.uri())
                .await
                .context("local to catalogue")?;
            eprintln!("Local to catalogue handoff confirmed");
            {
                let mut guard = controller.0.lock().await;
                let state = guard.as_mut().context("mixed state")?;
                anyhow::ensure!(
                    state.files.state().playback == Playback::Stopped,
                    "file overlaps Soloist"
                );
                anyhow::ensure!(
                    state.files.player.is_none(),
                    "file decoder retained during Soloist playback"
                );
                state
                    .command(RemoteAction::Next, 0, 0, false, "off")
                    .await?;
            }
            wait_for(&controller, file.uri())
                .await
                .context("explicit next to local")?;
            {
                let mut guard = controller.0.lock().await;
                let state = guard.as_mut().context("mixed state")?;
                state
                    .command(RemoteAction::Previous, 0, 0, false, "off")
                    .await?;
            }
            wait_for(&controller, song.uri())
                .await
                .context("previous to catalogue")?;
            anyhow::ensure!(
                errors.lock().unwrap().is_empty(),
                "controller errors: {:?}",
                errors.lock().unwrap()
            );
            Ok(())
        }
        .await;
        controller.reserve();
        controller.stop().await;
        eprintln!(
            "Handoff result: {result:?}; controller errors: {:?}",
            errors.lock().unwrap()
        );
        // Restore even when an assertion above failed.
        let restored: Result<()> = async {
            soloist
                .control(json!({"command":"play", "uri":song.uri()}))
                .await?;
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    let state = soloist.playback().await?;
                    if state.is_playing
                        && state
                            .item
                            .as_ref()
                            .is_some_and(|item| item.uri() == song.uri())
                        && state.progress_ms.is_some_and(|position| position < 2000)
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                Ok::<_, anyhow::Error>(())
            })
            .await??;
            soloist
                .control(json!({"command":"seek", "position_ms":saved.progress_ms.unwrap_or(0)}))
                .await?;
            Ok(())
        }
        .await;
        if !saved.is_playing {
            let _ = soloist.control(json!({"command":"pause"})).await;
        }
        soloist.control(json!({"command":"set_volume", "volume":saved.device.and_then(|device| device.volume_percent).unwrap_or(50)})).await?;
        soloist
            .control(json!({"command":"set_shuffle", "enabled":saved.shuffle_state}))
            .await?;
        soloist
            .control(
                json!({"command":"set_repeat_context", "enabled":saved.repeat_state == "context"}),
            )
            .await?;
        soloist
            .control(json!({"command":"set_repeat_track", "enabled":saved.repeat_state == "track"}))
            .await?;
        result.and(restored)
    }

    #[test]
    fn soloist_boundary_requires_an_end_or_wrap() {
        assert!(soloist_boundary(9900, 10010, 10000));
        assert!(soloist_boundary(9900, 40, 10000));
        assert!(!soloist_boundary(6000, 6100, 10000));
        assert!(!soloist_boundary(6000, 40, 10000));
        assert!(!soloist_boundary(9900, 9900, 10000));
        assert!(!soloist_boundary(0, 500, 0));
    }

    #[test]
    fn queued_episode_retains_its_kind_and_identity() {
        let item = item_from_uri("spotify:episode:example");
        assert!(matches!(item, PlayableItem::Episode(ref episode) if episode.id == "example"));
    }
}
