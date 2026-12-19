//! A local queue for collections containing files. Catalogue audio stays on
//! Soloist; the file decoder never joins Spotify Connect or streams a song.

use crate::clock::Instant;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use rand::seq::SliceRandom;
use serde_json::json;
use tokio::sync::{Mutex, watch};

use crate::api::{ApiError, PlayRequest, models::*};
use crate::backend::{ApiRequest, ApiResponse, MixedLine, RemoteAction};
use crate::mixed_queue::{Queue as PlayQueue, Repeat};
use crate::player::{EngineConfig, FilePlayer, LocalState, Playback};
use crate::soloist::Client;

/// Upcoming rows a queue read reports; the panel shows no more than this.
const QUEUE_SHOWN: usize = 100;
/// Spotify songs handed to Soloist after the playing one, so the phone and
/// any other Spotify app show what comes next. A local file ends the run.
const RUN_AHEAD: usize = 50;
/// Soloist can still report options from before a command this long after
/// it; a difference later than this was made in another Spotify app.
const OPTIONS_SETTLE: Duration = Duration::from_secs(2);
/// How long start_current waits for Soloist to confirm a start before it
/// returns and lets the tick keep checking; the lock is held meanwhile.
const START_INLINE: Duration = if cfg!(test) {
    Duration::from_millis(400)
} else {
    Duration::from_secs(10)
};
/// How long a started song may stay unconfirmed before it is retried.
const START_WAIT: Duration = if cfg!(test) {
    Duration::from_millis(600)
} else {
    Duration::from_secs(30)
};
/// Consecutive songs that never started which are skipped before giving up.
const MAX_SKIPS: u8 = 3;
/// A report from Soloist this soon after a Play, Pause or Seek may still
/// describe the moment before it.
const COMMAND_SETTLE: Duration = Duration::from_secs(1);

/// How long Soloist may fail to answer before the mixed queue gives up. A
/// busy computer misses an answer now and then.
const MISSED_ANSWERS: Duration = if cfg!(test) {
    Duration::from_secs(1)
} else {
    Duration::from_secs(10)
};
/// Reports in a row of a song the queue does not know before playback counts
/// as changed elsewhere: between two songs one can be empty or late.
const STRANGE_REPORTS: u8 = 3;

#[derive(Clone, Default)]
pub(crate) struct Controller(
    Arc<Mutex<Option<Playing>>>,
    Arc<AtomicU64>,
    Arc<tokio::sync::Notify>,
    /// How many scans of the local files folder have finished.
    Arc<AtomicU64>,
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
    /// This account's playback session. With it, Soloist is handed the songs
    /// ahead as a list instead of one song at a time.
    pub session: Option<librespot_core::session::Session>,
}

struct Playing {
    /// Identity of this live session, independent of newer prepared choices.
    ticket: u64,
    queue: PlayQueue<PlayableItem>,
    /// The playlist as the queue started, which its line's indexes name.
    songs: Arc<[PlayableItem]>,
    files: LocalDecoder,
    soloist: Client,
    context: Option<Context>,
    /// The context's name, for the other Spotify apps' "Playing from".
    context_name: Option<String>,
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
    session: Option<librespot_core::session::Session>,
    /// The songs Soloist holds after the playing one, in its order.
    held: Vec<String>,
    /// Whether Soloist was last told to repeat the playing song. It holds the
    /// song so its end can be caught when Soloist cannot carry on by itself.
    repeat_track_set: bool,
    /// When Spotifast last changed Soloist's shuffle or repeat.
    options_sent: Instant,
    /// Whether Soloist has reported the shuffle and repeat it was last told
    /// since. Until it has, a different report is Soloist yet to take them,
    /// or a play putting back the account's own, never a tap on the phone.
    options_seen: bool,
    /// A start Soloist has not confirmed yet: the position to settle at
    /// (options, seek, pause) once the song is heard.
    pending_settle: Option<u32>,
    /// Tries made at the current song, and songs skipped for never starting.
    start_attempts: u8,
    skips: u8,
    /// When Play, Pause or Seek was last sent to Soloist.
    commanded: Instant,
    /// Since when Soloist has not answered.
    silent_since: Option<Instant>,
    /// Reports in a row that named no song of this queue.
    strange: u8,
}

// Catalogue playback needs only Soloist. Keep the configuration, not a second
// audio player, until a file actually starts, and release it on handoff.
struct LocalDecoder {
    config: EngineConfig,
    player: Option<FilePlayer>,
    /// The controller's count of finished folder scans, and what it was
    /// when `player` started.
    scans: Arc<AtomicU64>,
    player_scan: u64,
}

impl LocalDecoder {
    fn new(config: &EngineConfig, scans: Arc<AtomicU64>) -> Self {
        Self {
            config: config.clone(),
            player: None,
            scans,
            player_scan: 0,
        }
    }

    fn load(&mut self, uri: &str, position: u32, playing: bool) -> Result<()> {
        // A player reads the folder only when it starts. One older than the
        // last scan does not know the files that scan found, so it goes.
        // Counted before the new player reads, so a scan finishing meanwhile
        // costs one more start rather than hiding its files.
        let scan = self.scans.load(Ordering::SeqCst);
        if self.player_scan != scan {
            self.player = None;
        }
        if self.player.is_none() {
            self.player = Some(FilePlayer::new(&self.config)?);
            self.player_scan = scan;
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
    /// The local files folder was read again: the next local song plays
    /// from a player that knows what is in it now.
    pub(crate) fn files_scanned(&self) {
        self.3.fetch_add(1, Ordering::SeqCst);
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
            session,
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
        let songs: Arc<[PlayableItem]> = items.clone().into();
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
                LocalDecoder::new(config, Arc::clone(&self.3)),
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
            songs,
            files,
            soloist,
            context: request.context_uri.as_ref().map(|uri| Context {
                uri: uri.clone(),
                kind: "playlist".into(),
            }),
            context_name: request.context_name.clone(),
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
            session,
            held: Vec::new(),
            repeat_track_set: true,
            options_sent: Instant::now(),
            options_seen: false,
            pending_settle: None,
            start_attempts: 0,
            skips: 0,
            commanded: Instant::now() - COMMAND_SETTLE,
            silent_since: None,
            strange: 0,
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
            | ApiRequest::Reshuffle { device_id }
            | ApiRequest::MixedOrder { device_id, .. }
            | ApiRequest::RemoveFromQueue { device_id, .. }
            | ApiRequest::MoveInQueue { device_id, .. }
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
            ApiRequest::Queue { seq } => Some(ApiResponse::MixedQueue {
                seq: *seq,
                by_hand: session.queue.end_of_hand_queued(),
                queue: Queue {
                    currently_playing: Some(session.queue.current().clone()),
                    // Enough for the panel; copying a whole long playlist on
                    // every refresh cost memory and time for rows never shown.
                    queue: session
                        .queue
                        .upcoming()
                        .take(QUEUE_SHOWN)
                        .cloned()
                        .collect(),
                },
                line: Some(MixedLine {
                    ticket: session.ticket,
                    line: session.queue.line(),
                    songs: Arc::clone(&session.songs),
                    previous: session.queue.previous_item().cloned().map(Box::new),
                }),
            }),
            // The top row started by itself before the click arrived. Another
            // copy further down is not the one chosen.
            ApiRequest::QueueJump { index: 0, uri, .. }
                if session.queue.current().uri() == uri
                    && session
                        .queue
                        .upcoming()
                        .next()
                        .is_none_or(|item| item.uri() != uri) =>
            {
                Some(ApiResponse::Remote {
                    action: RemoteAction::Play,
                    result: Ok(()),
                })
            }
            ApiRequest::QueueJump { index, uri, .. } => {
                let position = if session
                    .queue
                    .upcoming()
                    .nth(*index)
                    .is_some_and(|item| item.uri() == uri)
                {
                    Some(*index)
                } else {
                    // The copy that moved up as songs started, not a nearer one.
                    let line: Vec<&str> = session.queue.upcoming().map(PlayableItem::uri).collect();
                    crate::mixed_queue::moved_up(&[(*index, uri.as_str())], &line)
                        .first()
                        .copied()
                        .or_else(|| line.iter().position(|row| row == uri))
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
            ApiRequest::MixedOrder {
                ticket,
                order,
                shuffle,
                ahead,
                ..
            } => {
                // The order on show, unless the queue changed since the line
                // it came from: then an order of its own, and the app reads
                // the queue again.
                let taken = *ticket == session.ticket && session.queue.reorder(order.clone());
                if taken {
                    session.shuffle = *shuffle;
                } else if *ahead {
                    session
                        .queue
                        .deal_ahead(|rows| rows.shuffle(&mut rand::rng()));
                    session.shuffle = true;
                } else {
                    session.shuffle(*shuffle);
                }
                Some(ApiResponse::Remote {
                    action: RemoteAction::Shuffle,
                    result: session.sync_hold().await.map_err(failure),
                })
            }
            ApiRequest::Reshuffle { .. } => {
                session
                    .queue
                    .deal_ahead(|rows| rows.shuffle(&mut rand::rng()));
                session.shuffle = true;
                Some(ApiResponse::Remote {
                    action: RemoteAction::Shuffle,
                    result: session.sync_hold().await.map_err(failure),
                })
            }
            ApiRequest::RemoveFromQueue { rows, by_hand, .. } => {
                let result = session.remove(rows, *by_hand).await.map_err(failure);
                Some(ApiResponse::QueueRemoved { result })
            }
            ApiRequest::MoveInQueue { from, to, uri, .. } => {
                let result = session.move_queued(*from, *to, uri).await.map_err(failure);
                Some(ApiResponse::QueueMoved { result })
            }
            ApiRequest::AddToQueue {
                uri, item, label, ..
            } => {
                session.queue.add(prepared_item(uri, item.as_deref()));
                // Soloist's list no longer matches; a failure here only
                // delays the next song's fresh list, so the add stands.
                let _ = session.sync_hold().await;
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
                let _ = session.sync_hold().await;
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
        self.pending_settle = None;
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
            self.options_told();
            let requested_at = Instant::now();
            let handed = self.play_run(&uri).await;
            if handed.is_none() {
                self.soloist
                    .control(json!({"command":"play", "uri":uri}))
                    .await?;
            }
            self.held = handed.unwrap_or_default();
            // Seek only after the requested item has replaced the old one.
            let expected = self.queue.current().clone();
            let deadline = Instant::now() + START_INLINE;
            loop {
                let (state, buffering) = self.soloist.playback_status().await?;
                if confirms_start(&state, buffering, &expected, requested_at.elapsed()) {
                    self.settle_start(position).await?;
                    break;
                }
                if Instant::now() >= deadline {
                    // Not a failure yet: the tick keeps watching, applies
                    // the options when the song is heard, and retries or
                    // skips it if it never starts.
                    log::warn!("Soloist has not started the selected song yet");
                    self.pending_settle = Some(position);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        Ok(())
    }

    /// Notes that Soloist was just told its shuffle and repeat.
    fn options_told(&mut self) {
        self.options_sent = Instant::now();
        self.options_seen = false;
    }

    /// Applies the options, seek and pause once Soloist plays the song.
    async fn settle_start(&mut self, position: u32) -> Result<()> {
        self.pending_settle = None;
        // Apply these after the new context has loaded: a play command
        // can otherwise overwrite options and an early seek. A new context
        // starts with the shuffle Spotify remembers for the account, which
        // this queue, shuffled by itself, never wants.
        self.soloist
            .control(json!({"command":"set_shuffle", "enabled":false}))
            .await?;
        self.soloist
            .control(json!({"command":"set_repeat_context", "enabled":false}))
            .await?;
        self.repeat_track_set = self.hold();
        self.soloist
            .control(json!({"command":"set_repeat_track", "enabled":self.repeat_track_set}))
            .await?;
        self.options_told();
        if position > 0 {
            let deadline = Instant::now() + START_INLINE;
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
        Ok(())
    }

    async fn advance(&mut self, natural: bool) -> Result<()> {
        if !natural && self.follows_by_skip() {
            // Soloist already holds the next song: skip to it, gaplessly,
            // instead of loading a fresh list.
            self.soloist.control(json!({"command":"skip_next"})).await?;
            self.queue.jump(0);
            self.held.remove(0);
            self.finished = false;
            self.buffering = false;
            self.position = 0;
            self.observed = Instant::now();
            self.started = Instant::now();
            self.confirmed = false;
            self.playing = true;
            return self.sync_hold().await;
        }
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
                let state = self.soloist.playback().await;
                if self.answered(state)?.is_some_and(|state| state.is_playing) {
                    bail!("Playback changed outside Spotifast; the local file has been stopped");
                }
            }
        } else {
            if self.last_poll.elapsed() < Duration::from_millis(200) {
                return Ok(false);
            }
            self.last_poll = Instant::now();
            let status = self.soloist.playback_status().await;
            let Some((state, buffering)) = self.answered(status)? else {
                return Ok(false);
            };
            if state
                .device
                .as_ref()
                .is_some_and(|device| !device.is_active)
            {
                bail!("Playback moved to another device");
            }
            let adopted = self.adopt_options(&state).await?;
            if state
                .item
                .as_ref()
                .is_some_and(|item| same_song(self.queue.current(), item))
            {
                self.strange = 0;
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
                // Only a held song wraps; otherwise Soloist carries on to
                // the next song itself, and that is followed below.
                let ended = self.repeat_track_set
                    && self.confirmed
                    && self.playing
                    && state.is_playing
                    && soloist_boundary(self.position, next_position, duration);
                if ended && self.queue.repeat != Repeat::Track {
                    self.advance(true).await?;
                    return Ok(true);
                }
                if self.commanded.elapsed() < COMMAND_SETTLE {
                    // Soloist can still describe the moment before a Play,
                    // Pause or Seek; the command's own result stands.
                    return Ok(adopted);
                }
                if let Some(item) = state.item
                    && item.uri() == self.queue.current().uri()
                {
                    self.queue.update_current(item);
                }
                self.position = next_position;
                self.observed = Instant::now();
                self.playing = state.is_playing;
                self.confirmed = true;
                self.start_attempts = 0;
                self.skips = 0;
                if let Some(position) = self.pending_settle {
                    self.settle_start(position).await?;
                }
                return Ok(adopted);
            } else if self.confirmed {
                if let Some(item) = state.item
                    && let uri = self.listed_uri(&item)
                    && (self.follow(&uri) || self.resync(&uri))
                {
                    // Soloist moved through the songs it was handed, by
                    // itself or from the phone: the queue moves with it.
                    self.strange = 0;
                    if item.uri() == uri {
                        self.queue.update_current(item);
                    }
                    self.position = state.progress_ms.unwrap_or(0);
                    self.observed = Instant::now();
                    self.playing = state.is_playing;
                    self.buffering = buffering;
                    self.sync_hold().await?;
                    return Ok(true);
                }
                self.strange += 1;
                if self.strange < STRANGE_REPORTS {
                    return Ok(adopted);
                }
                // Respect playback chosen in another client; do not fight it.
                bail!(
                    "Playback changed outside Spotifast; select the playlist again to resume its local queue"
                );
            } else if self.started.elapsed() > START_WAIT {
                // A start or a skip to a held song that never landed: load
                // it again once, then move on to the next song rather than
                // end the session over one song Soloist cannot play.
                let at = self.position;
                self.start_attempts += 1;
                if self.start_attempts < 2 {
                    self.start_current(at).await?;
                    return Ok(true);
                }
                self.start_attempts = 0;
                self.skips += 1;
                log::warn!(
                    "Soloist did not start {}; skipping it",
                    self.queue.current().uri()
                );
                anyhow::ensure!(
                    self.skips <= MAX_SKIPS && self.queue.advance(false),
                    "Soloist did not start the selected song"
                );
                self.start_current(0).await?;
                return Ok(true);
            }
            return Ok(adopted);
        }
        Ok(false)
    }

    /// Soloist's answer, or `None` for one it missed while it has answered
    /// recently: the queue waits for the next instead of ending.
    fn answered<T>(&mut self, answer: Result<T>) -> Result<Option<T>> {
        match answer {
            Ok(answer) => {
                self.silent_since = None;
                Ok(Some(answer))
            }
            Err(error) => {
                let since = *self.silent_since.get_or_insert_with(Instant::now);
                if since.elapsed() > MISSED_ANSWERS {
                    return Err(error);
                }
                log::debug!("Soloist missed an answer: {error:#}");
                Ok(None)
            }
        }
    }

    /// The name the queue has for a song Soloist reports: Spotify can play
    /// another release of it, under another URI.
    fn listed_uri(&self, reported: &PlayableItem) -> String {
        let near = || {
            self.queue
                .upcoming()
                .take(self.queue.manual_len() + RUN_AHEAD)
        };
        near()
            .find(|item| item.uri() == reported.uri())
            .or_else(|| near().find(|item| same_song(item, reported)))
            .map_or_else(|| reported.uri().to_owned(), |item| item.uri().to_owned())
    }

    /// The Spotify songs that come after the playing one, up to the next
    /// local file or the first song already in the list: what Soloist should
    /// hold.
    fn run_ahead(&self) -> Vec<String> {
        upcoming_run(
            self.queue.current().uri(),
            self.queue.upcoming().map(PlayableItem::uri),
        )
    }

    /// Whether Soloist must hold the playing song on repeat: the listener
    /// chose it, nothing follows that Soloist can play, or the queue changed
    /// since Soloist was handed its list, which the next song then renews.
    fn hold(&self) -> bool {
        self.queue.repeat == Repeat::Track || self.held.is_empty() || !self.holds_the_run()
    }

    /// Whether what Soloist holds is still what the queue says follows. The
    /// run Soloist holds shortens as it plays through it while the queue's
    /// run refills to its cap, so the held songs only need to be its start.
    fn holds_the_run(&self) -> bool {
        self.run_ahead().starts_with(&self.held)
    }

    fn follows_by_skip(&self) -> bool {
        !self.repeat_track_set
            && !self.finished
            && !local(self.queue.current())
            && !self.held.is_empty()
            && self.holds_the_run()
    }

    /// Tells Soloist whether to hold the song, when that has changed.
    async fn sync_hold(&mut self) -> Result<()> {
        if local(self.queue.current()) || self.finished {
            return Ok(());
        }
        let hold = self.hold();
        if hold != self.repeat_track_set {
            self.soloist
                .control(json!({"command":"set_repeat_track", "enabled":hold}))
                .await?;
            self.repeat_track_set = hold;
            self.options_told();
        }
        Ok(())
    }

    /// Plays `uri` on Soloist followed by the songs ahead, as one list over
    /// this account's playback session, and returns what Soloist now holds
    /// after it. `None` when nothing was sent: without the session, when
    /// Spotify refuses, or for a lone song from no listed context. The caller
    /// then plays the song alone over Soloist's local commands.
    ///
    /// The list names the context the queue was started from, so the phone
    /// shows "Playing from" the playlist instead of "Play queue". Soloist
    /// still gets the explicit songs, never the whole context: it must not
    /// carry on into a local file it cannot play. A lone song before a local
    /// file goes the same way, as a one-song list, when there is a context.
    async fn play_run(&self, uri: &str) -> Option<Vec<String>> {
        let after = self.run_ahead();
        let (Some(session), Some(device)) = (&self.session, self.device.id.as_deref()) else {
            return None;
        };
        let body = run_command(
            uri,
            &after,
            self.context.as_ref().map(|context| context.uri.as_str()),
            self.context_name.as_deref(),
        )?;
        match crate::sonos::command(session, device, &body).await {
            Ok(()) => Some(after),
            Err(error) => {
                log::debug!("Soloist could not take the songs ahead as a list: {error}");
                None
            }
        }
    }

    /// Moves the queue to `uri` when it is where Soloist would have gone:
    /// one of the songs it holds, or the song before. False otherwise.
    fn follow(&mut self, uri: &str) -> bool {
        let upcoming: Vec<&str> = self
            .queue
            .upcoming()
            .take(self.held.len())
            .map(PlayableItem::uri)
            .collect();
        if let Some(skipped) = followed(&self.held, &upcoming, uri) {
            self.queue.jump(skipped);
            self.held.drain(..=skipped);
            return true;
        }
        // Previous on the phone: Soloist's list still follows the song.
        let mut back = self.queue.clone();
        if back.previous() && back.current().uri() == uri {
            let interrupted = self.queue.current().uri().to_owned();
            self.queue = back;
            self.held.insert(0, interrupted);
            return true;
        }
        false
    }

    /// Soloist is playing a song the queue lists ahead, but not the one its
    /// list says comes next: a queued song or a row removed raced the
    /// transition. The queue moves to that song and keeps the rows it skipped
    /// that were queued by hand; the song's end then loads a fresh list.
    /// False for a song the queue does not know.
    fn resync(&mut self, uri: &str) -> bool {
        let window = self.queue.manual_len() + self.held.len().max(1);
        let Some(index) = self
            .queue
            .upcoming()
            .take(window)
            .position(|item| item.uri() == uri)
        else {
            return false;
        };
        if !self.queue.play_at(index) {
            return false;
        }
        let at = self.held.iter().position(|held| held == uri);
        match at {
            Some(at) => {
                self.held.drain(..=at);
            }
            None => self.held.clear(),
        }
        true
    }

    /// Takes up Shuffle or Repeat changed in another Spotify app, such as
    /// the phone. Soloist plays the list as handed, so its own shuffle and
    /// repeat go back to what this queue needs, and the queue changes.
    async fn adopt_options(&mut self, state: &PlaybackState) -> Result<bool> {
        let held = if self.repeat_track_set {
            "track"
        } else {
            "off"
        };
        if !self.options_seen {
            // Only a change after Soloist showed what it was told is the
            // listener's. Before that, tell it again now and then.
            if !state.shuffle_state && state.repeat_state == held {
                self.options_seen = true;
            } else if self.confirmed && self.options_sent.elapsed() >= OPTIONS_SETTLE {
                self.soloist
                    .control(json!({"command":"set_shuffle", "enabled":false}))
                    .await?;
                self.soloist
                    .control(json!({"command":"set_repeat_context", "enabled":false}))
                    .await?;
                self.soloist
                    .control(json!({"command":"set_repeat_track", "enabled":self.repeat_track_set}))
                    .await?;
                self.options_told();
            }
            return Ok(false);
        }
        if self.options_sent.elapsed() < OPTIONS_SETTLE || !self.confirmed {
            return Ok(false);
        }
        let shuffle = state.shuffle_state;
        let repeat = (state.repeat_state != held).then_some(match state.repeat_state.as_str() {
            "context" => Repeat::Context,
            "track" => Repeat::Track,
            _ => Repeat::Off,
        });
        if !shuffle && repeat.is_none() {
            return Ok(false);
        }
        if shuffle {
            // Soloist's shuffle is always off here, so on means a tap.
            self.shuffle(!self.shuffle);
            self.soloist
                .control(json!({"command":"set_shuffle", "enabled":false}))
                .await?;
        }
        if let Some(repeat) = repeat {
            self.queue.repeat = repeat;
            self.soloist
                .control(json!({"command":"set_repeat_context", "enabled":false}))
                .await?;
            self.repeat_track_set = self.hold();
            self.soloist
                .control(json!({"command":"set_repeat_track", "enabled":self.repeat_track_set}))
                .await?;
        } else {
            self.sync_hold().await?;
        }
        self.options_told();
        Ok(true)
    }

    /// Takes the named rows of Next up out of line, also when a song started
    /// meanwhile. A row that no longer waits is left alone.
    async fn remove(&mut self, rows: &[(usize, String)], by_hand: usize) -> Result<()> {
        let upcoming: Vec<&str> = self.queue.upcoming().map(PlayableItem::uri).collect();
        let queued = self.queue.end_of_hand_queued();
        let mut indexes = crate::mixed_queue::rows_to_remove(rows, by_hand, &upcoming, queued);
        anyhow::ensure!(
            !indexes.is_empty(),
            "The queue changed. Refresh it and try again."
        );
        indexes.sort_unstable();
        indexes.dedup();
        for index in indexes.into_iter().rev() {
            self.queue.remove(index);
        }
        self.sync_hold().await
    }

    /// Moves one queued song within Playing next. The row must still hold
    /// the song the user dragged, or the queue changed under the drag.
    async fn move_queued(&mut self, from: usize, to: usize, uri: &str) -> Result<()> {
        let manual = self.queue.manual_len();
        let holds = from < manual
            && self
                .queue
                .upcoming()
                .nth(from)
                .is_some_and(|item| item.uri() == uri);
        anyhow::ensure!(
            holds && to <= manual && self.queue.move_manual(from, to),
            "The queue changed. Refresh it and try again."
        );
        self.sync_hold().await
    }

    /// Moves these songs, in this order, to the front of the shuffled context
    /// after the current one: a restart shows the Next up it closed with.
    /// Songs the context lacks are skipped; each occurrence is used once.
    fn put_first(&mut self, uris: &[String]) {
        self.queue
            .put_first(uris, |item, uri| item.uri() == uri.as_str());
    }

    fn shuffle(&mut self, enabled: bool) {
        let line = self.queue.line();
        // While a queued song plays, the anchor is the last context song
        // heard; keeping it first leaves the rest of the playlist ahead.
        let order = if enabled {
            line.shuffled(|order| order.shuffle(&mut rand::rng()))
        } else {
            line.unshuffled()
        };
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
        if self.finished && matches!(action, RemoteAction::Next | RemoteAction::Previous) {
            // The end of the queue stopped it, not the listener.
            self.playing = true;
        }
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
                self.commanded = Instant::now();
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
                self.commanded = Instant::now();
            }
            RemoteAction::Volume { .. } => {
                self.soloist
                    .control(json!({"command":"set_volume", "volume":percent}))
                    .await?;
                self.files.volume((u32::from(percent) * 65535 / 100) as u16);
                self.device.volume_percent = Some(percent);
            }
            RemoteAction::Shuffle => {
                self.shuffle(flag);
                // The songs ahead changed, so Soloist's list is out of date.
                self.sync_hold().await?;
            }
            RemoteAction::Repeat => {
                self.queue.repeat = match repeat {
                    "track" => Repeat::Track,
                    "context" => Repeat::Context,
                    _ => Repeat::Off,
                };
                self.sync_hold().await?;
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

/// The Spotify songs at the head of `upcoming`, up to the first local file.
///
/// A song is never listed twice: Soloist makes its id for a list's entry from
/// the song, so it takes two copies for one. It put them side by side when
/// shuffling and skipped both at once. The song before a repeat is held like
/// the one before a local file, and its end loads the list that follows.
fn upcoming_run<'a>(current: &'a str, upcoming: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut listed = std::collections::HashSet::from([current]);
    upcoming
        .take_while(|uri| !uri.starts_with("spotify:local:") && listed.insert(uri))
        .take(RUN_AHEAD)
        .map(str::to_owned)
        .collect()
}

/// The Connect play that hands Soloist `uri` and the songs `after` it, or
/// `None` when the song should be played alone. A listed context labels the
/// list (see `crate::sonos::play_in_context`), even for a lone song; without
/// one, a lone song is played alone and a list is anonymous, as before.
fn run_command(
    uri: &str,
    after: &[String],
    context: Option<&str>,
    name: Option<&str>,
) -> Option<serde_json::Value> {
    let uris: Vec<String> = std::iter::once(uri.to_owned())
        .chain(after.iter().cloned())
        .collect();
    if let Some(body) =
        context.and_then(|context| crate::sonos::play_in_context(&uris, context, name))
    {
        return Some(body);
    }
    if after.is_empty() {
        return None;
    }
    crate::sonos::command_body(
        RemoteAction::Play,
        Some(&PlayRequest::tracks(uris)),
        0,
        false,
        "",
    )
}

/// How many held songs Soloist passed to reach `uri`, less one, when the
/// queue still lists them in the same order: `jump` takes that index.
fn followed(held: &[String], upcoming: &[&str], uri: &str) -> Option<usize> {
    held.iter()
        .zip(upcoming)
        .take_while(|(held, upcoming)| held.as_str() == **upcoming)
        .position(|(held, _)| held == uri)
}

/// A late acknowledgement can arrive after the first two seconds of audio.
/// Allow elapsed request time, but still reject an old same-song position and
/// buffering reports until the requested playback is actually observed.
fn confirms_start(
    state: &PlaybackState,
    buffering: bool,
    expected: &PlayableItem,
    elapsed: Duration,
) -> bool {
    let latest = elapsed.as_millis().min(u128::from(u32::MAX)) as u32;
    !buffering
        && state.is_playing
        && state
            .item
            .as_ref()
            .is_some_and(|item| same_song(expected, item))
        && state
            .progress_ms
            .is_some_and(|position| position <= latest.saturating_add(2000))
}

/// Whether Soloist's `reported` item is the `expected` one. Spotify can play
/// a different release of a song for the account's market, so a reported URI
/// that differs still counts when it names the same recording: the relinked
/// original, or the same title, artists and length.
fn same_song(expected: &PlayableItem, reported: &PlayableItem) -> bool {
    if expected.uri() == reported.uri() {
        return true;
    }
    let (PlayableItem::Track(expected), PlayableItem::Track(reported)) = (expected, reported)
    else {
        return false;
    };
    if expected.is_local || reported.is_local {
        return false;
    }
    let relinked_to = |track: &Track, other: &Track| {
        track
            .linked_from
            .as_ref()
            .is_some_and(|linked| linked.uri == other.uri)
    };
    if relinked_to(reported, expected) || relinked_to(expected, reported) {
        return true;
    }
    // A bare URI placeholder names nothing to compare.
    let named = |track: &Track| !track.name.is_empty() && track.name != track.uri;
    named(expected)
        && named(reported)
        && !expected.artists.is_empty()
        && expected.name.eq_ignore_ascii_case(&reported.name)
        && expected
            .artists
            .iter()
            .map(|artist| artist.name.as_str())
            .eq(reported.artists.iter().map(|artist| artist.name.as_str()))
        && expected.duration_ms.abs_diff(reported.duration_ms) <= 2000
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
        let expected = item_from_uri(uri);
        assert!(confirms_start(
            &state,
            false,
            &expected,
            Duration::from_secs(4)
        ));
        assert!(!confirms_start(
            &state,
            true,
            &expected,
            Duration::from_secs(4)
        ));
        assert!(!confirms_start(
            &state,
            false,
            &item_from_uri("spotify:track:other"),
            Duration::from_secs(4)
        ));
        state.progress_ms = Some(90000);
        assert!(!confirms_start(
            &state,
            false,
            &expected,
            Duration::from_secs(4)
        ));
        state.progress_ms = Some(300);
        assert!(confirms_start(
            &state,
            false,
            &expected,
            Duration::from_millis(400)
        ));
        state.is_playing = false;
        assert!(!confirms_start(
            &state,
            false,
            &expected,
            Duration::from_secs(4)
        ));
    }

    fn song(uri: &str, name: &str, artist: &str, duration_ms: u32) -> PlayableItem {
        PlayableItem::Track(Track {
            uri: uri.into(),
            id: uri.strip_prefix("spotify:track:").map(str::to_owned),
            name: name.into(),
            duration_ms,
            artists: vec![ArtistRef {
                name: artist.into(),
                ..ArtistRef::default()
            }],
            ..Track::default()
        })
    }

    #[test]
    fn a_relinked_song_confirms_a_start_under_its_other_uri() {
        let asked = song("spotify:track:one", "Song", "Band", 200_000);
        let heard = song("spotify:track:two", "song", "Band", 200_500);
        assert!(same_song(&asked, &heard));
        // A different recording, or a bare placeholder, is not it.
        assert!(!same_song(
            &asked,
            &song("spotify:track:two", "Song", "Other", 200_000)
        ));
        assert!(!same_song(
            &asked,
            &song("spotify:track:two", "Song", "Band", 260_000)
        ));
        assert!(!same_song(
            &item_from_uri("spotify:track:one"),
            &item_from_uri("spotify:track:two")
        ));
        // Spotify's own relink record settles it without the metadata.
        let PlayableItem::Track(mut linked) = item_from_uri("spotify:track:two") else {
            unreachable!()
        };
        linked.linked_from = Some(LinkedTrack {
            uri: "spotify:track:one".into(),
            ..LinkedTrack::default()
        });
        assert!(same_song(
            &item_from_uri("spotify:track:one"),
            &PlayableItem::Track(linked)
        ));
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
                    session: None,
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
        let Some(ApiResponse::MixedQueue { queue, .. }) =
            controller.dispatch(&ApiRequest::Queue { seq: 7 }).await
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
        let Some(ApiResponse::MixedQueue { queue, .. }) =
            controller.dispatch(&ApiRequest::Queue { seq: 8 }).await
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
                    session: None,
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
    fn the_run_ahead_stops_at_a_local_file_and_follows_only_matching_songs() {
        let upcoming = [
            "spotify:track:a",
            "spotify:track:b",
            "spotify:local:x",
            "spotify:track:c",
        ];
        assert_eq!(
            upcoming_run("spotify:track:now", upcoming.into_iter()),
            ["spotify:track:a", "spotify:track:b"]
        );
        let held: Vec<String> = ["spotify:track:a", "spotify:track:b", "spotify:track:a"]
            .map(String::from)
            .to_vec();
        let same = ["spotify:track:a", "spotify:track:b", "spotify:track:a"];
        assert_eq!(followed(&held, &same, "spotify:track:a"), Some(0));
        assert_eq!(followed(&held, &same, "spotify:track:b"), Some(1));
        // A queue that changed under the list is not followed past the change.
        let changed = ["spotify:track:a", "spotify:track:new", "spotify:track:a"];
        assert_eq!(followed(&held, &changed, "spotify:track:b"), None);
        assert_eq!(followed(&held, &same, "spotify:track:other"), None);
    }

    /// A stand-in Soloist: plays what it is told and reports its options.
    #[derive(Default)]
    struct FakeSoloist {
        uri: String,
        shuffle: bool,
        repeat: &'static str,
        /// The context Soloist reports playing from, if any.
        context: Option<&'static str>,
        /// A song Soloist accepts the play of but never starts.
        refuse: Option<&'static str>,
        /// Answers Soloist will still miss.
        miss: usize,
        paused: bool,
        /// The shuffle Spotify remembers for the account, which a play of a
        /// new song puts back.
        account_shuffle: bool,
    }

    async fn fake_soloist(
        state: Arc<std::sync::Mutex<FakeSoloist>>,
    ) -> (u16, tokio::task::JoinHandle<()>) {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
                let command = socket.next().await.unwrap().unwrap();
                let command: serde_json::Value =
                    serde_json::from_str(command.to_text().unwrap()).unwrap();
                let name = command["command"].as_str().unwrap().to_owned();
                if name == "get_state" && state.lock().unwrap().miss > 0 {
                    state.lock().unwrap().miss -= 1;
                    continue;
                }
                let response = {
                    let mut state = state.lock().unwrap();
                    match name.as_str() {
                        "get_state" => json!({"type":"playback_state", "is_active":true,
                            "status":if state.paused {"paused"} else {"playing"}, "volume":50, "position":{"position_ms":0},
                            "options":{"shuffle":state.shuffle, "repeat":state.repeat},
                            "context":{"uri":state.context.unwrap_or_default(), "entity_type":"playlist"},
                            "item":{"entity_type":"track", "uri":state.uri,
                                "decorations":{"playback":{"duration_ms":180000}}}}),
                        "get_queue" => json!({"type":"queue_changed", "upcoming":[]}),
                        other => {
                            match other {
                                "pause" => state.paused = true,
                                "play" if command["uri"].is_null() => state.paused = false,
                                "play" => {
                                    state.paused = false;
                                    state.shuffle = state.account_shuffle;
                                    let uri = command["uri"].as_str().unwrap();
                                    if state.refuse != Some(uri) {
                                        state.uri = uri.to_owned();
                                    }
                                }
                                "set_shuffle" => state.shuffle = command["enabled"] == true,
                                "set_repeat_track" => {
                                    state.repeat = if command["enabled"] == true {
                                        "track"
                                    } else {
                                        "off"
                                    }
                                }
                                "set_repeat_context" if command["enabled"] == true => {
                                    state.repeat = "context"
                                }
                                _ => {}
                            }
                            json!({"type":"command_result", "command":other})
                        }
                    }
                };
                socket
                    .send(Message::Text(response.to_string().into()))
                    .await
                    .unwrap();
            }
        });
        (port, server)
    }

    /// A mixed queue over `songs` playing on a fake Soloist, with the list
    /// handed over as a session would have.
    async fn mixed_over(
        fake: &Arc<std::sync::Mutex<FakeSoloist>>,
        songs: &[String],
        hand_over: bool,
    ) -> (Controller, tokio::task::JoinHandle<()>) {
        let (port, server) = fake_soloist(Arc::clone(fake)).await;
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
        let (cancel, receiver) = watch::channel(0);
        // The session lives as long as the test.
        std::mem::forget(cancel);
        controller
            .start(Start {
                items: songs.iter().map(|uri| item_from_uri(uri)).collect(),
                request: &PlayRequest::default(),
                shuffle: false,
                config: &config,
                soloist,
                cancelled: receiver,
                notify: Arc::new(|_| {}),
                ticket: controller.reserve(),
                session: None,
            })
            .await
            .unwrap();
        if hand_over {
            let mut guard = controller.0.lock().await;
            let playing = guard.as_mut().unwrap();
            playing.held = playing.run_ahead();
            playing.sync_hold().await.unwrap();
        }
        wait_until(&controller, |playing| playing.confirmed).await;
        (controller, server)
    }

    fn remote(action: RemoteAction, flag: bool, repeat: &str) -> ApiRequest {
        ApiRequest::Remote {
            action,
            device_id: Some("test".into()),
            play: None,
            position_ms: 0,
            percent: 0,
            flag,
            repeat: repeat.into(),
        }
    }

    fn fake_playing(uri: &str) -> Arc<std::sync::Mutex<FakeSoloist>> {
        Arc::new(std::sync::Mutex::new(FakeSoloist {
            uri: uri.into(),
            repeat: "off",
            ..Default::default()
        }))
    }

    /// A shuffle or repeat chosen in Spotifast reaches Soloist at once: its
    /// list is out of date after a shuffle, and repeat-one must be held.
    #[tokio::test]
    async fn shuffle_and_repeat_commands_resync_what_soloist_holds() {
        let songs: Vec<String> = (0..10).map(|id| format!("spotify:track:{id}")).collect();
        let fake = fake_playing(&songs[0]);
        let (controller, server) = mixed_over(&fake, &songs, true).await;
        assert_eq!(fake.lock().unwrap().repeat, "off");

        controller
            .dispatch(&remote(RemoteAction::Repeat, false, "track"))
            .await
            .unwrap();
        assert_eq!(fake.lock().unwrap().repeat, "track");
        controller
            .dispatch(&remote(RemoteAction::Repeat, false, "off"))
            .await
            .unwrap();
        assert_eq!(
            fake.lock().unwrap().repeat,
            "off",
            "the list still matches, so Soloist carries on"
        );

        // A shuffle mid-song: Soloist's list is the old order, so it must
        // hold this song and let the next one load the new list.
        controller
            .dispatch(&remote(RemoteAction::Shuffle, true, ""))
            .await
            .unwrap();
        assert_eq!(fake.lock().unwrap().repeat, "track");
        {
            let guard = controller.0.lock().await;
            let playing = guard.as_ref().unwrap();
            assert!(playing.repeat_track_set);
            assert!(playing.shuffle);
        }
        controller.reserve();
        controller.stop().await;
        server.abort();
    }

    /// Under a heavy game Soloist misses an answer. That ended the queue, with
    /// its order and the songs queued by hand.
    #[tokio::test]
    async fn one_missed_soloist_answer_keeps_the_mixed_queue() {
        let songs: Vec<String> = (0..4).map(|id| format!("spotify:track:{id}")).collect();
        let fake = fake_playing(&songs[0]);
        let (controller, server) = mixed_over(&fake, &songs, true).await;
        fake.lock().unwrap().miss = 2;
        let asked = Instant::now();
        while fake.lock().unwrap().miss > 0 && asked.elapsed() < Duration::from_secs(5) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(fake.lock().unwrap().miss, 0);
        {
            let guard = controller.0.lock().await;
            let playing = guard.as_ref().expect("the queue plays on");
            assert_eq!(playing.queue.upcoming().count(), 3);
        }
        // A player that is gone does end it.
        fake.lock().unwrap().miss = usize::MAX;
        tokio::time::sleep(MISSED_ANSWERS + Duration::from_millis(1500)).await;
        assert!(controller.0.lock().await.is_none());
        controller.reserve();
        server.abort();
    }

    /// Shuffle queue deals what is still ahead, keeping queued songs first.
    #[tokio::test]
    async fn shuffle_queue_only_reorders_what_is_still_ahead() {
        let songs: Vec<String> = (0..30).map(|id| format!("spotify:track:{id}")).collect();
        let fake = fake_playing(&songs[0]);
        let (controller, server) = mixed_over(&fake, &songs, false).await;
        {
            let mut guard = controller.0.lock().await;
            let queue = &mut guard.as_mut().unwrap().queue;
            for _ in 0..10 {
                queue.advance(false);
            }
            queue.add(item_from_uri("spotify:track:queued"));
        }
        let response = controller
            .dispatch(&ApiRequest::Reshuffle {
                device_id: Some("test".into()),
            })
            .await;
        assert!(matches!(
            response,
            Some(ApiResponse::Remote {
                action: RemoteAction::Shuffle,
                ..
            })
        ));
        let guard = controller.0.lock().await;
        let playing = guard.as_ref().unwrap();
        let mut rows: Vec<&str> = playing.queue.upcoming().map(PlayableItem::uri).collect();
        assert!(playing.shuffle);
        assert_eq!(rows.remove(0), "spotify:track:queued");
        assert_ne!(rows, songs[11..], "a new order");
        rows.sort_unstable();
        let mut ahead: Vec<&str> = songs[11..].iter().map(String::as_str).collect();
        ahead.sort_unstable();
        assert_eq!(rows, ahead, "no song heard already comes back");
        drop(guard);
        controller.reserve();
        controller.stop().await;
        server.abort();
    }

    /// The queue ended, then a song was added: Next loaded it paused.
    #[tokio::test]
    async fn next_after_the_end_plays_a_newly_queued_song() {
        let songs = vec!["spotify:track:last".to_string()];
        let fake = fake_playing(&songs[0]);
        let (controller, server) = mixed_over(&fake, &songs, false).await;
        controller
            .dispatch(&remote(RemoteAction::Next, false, ""))
            .await
            .unwrap();
        assert!(fake.lock().unwrap().paused, "nothing follows");
        controller
            .dispatch(&ApiRequest::AddToQueue {
                uri: "spotify:track:added".into(),
                item: None,
                device_id: Some("test".into()),
                label: String::new(),
            })
            .await
            .unwrap();
        controller
            .dispatch(&remote(RemoteAction::Next, false, ""))
            .await
            .unwrap();
        assert_eq!(fake.lock().unwrap().uri, "spotify:track:added");
        assert!(!fake.lock().unwrap().paused);
        assert!(controller.0.lock().await.as_ref().unwrap().playing);
        controller.reserve();
        controller.stop().await;
        server.abort();
    }

    /// Soloist tells the songs of a list apart by an id it makes from the song,
    /// so two copies look like one: shuffled they sat side by side on top of
    /// Next up, and a skip passed both. The list ends before the repeat, and
    /// the queue itself keeps both copies.
    #[tokio::test]
    async fn a_list_for_soloist_never_holds_a_song_twice() {
        let songs: Vec<String> = ["a", "b", "c", "d"]
            .map(|id| format!("spotify:track:{id}"))
            .to_vec();
        let fake = fake_playing(&songs[0]);
        let (controller, server) = mixed_over(&fake, &songs, true).await;
        // Queued by hand, and further on in the playlist too.
        for uri in [&songs[2], &songs[0]] {
            controller
                .dispatch(&ApiRequest::AddToQueue {
                    uri: uri.clone(),
                    item: None,
                    device_id: Some("test".into()),
                    label: String::new(),
                })
                .await
                .unwrap();
        }
        {
            let guard = controller.0.lock().await;
            let playing = guard.as_ref().unwrap();
            assert_eq!(
                playing.run_ahead(),
                [songs[2].clone()],
                "the playing song queued again ends the list"
            );
            assert_eq!(playing.queue.upcoming().count(), 5, "the queue has both");
        }
        assert_eq!(
            upcoming_run("x", ["a", "b", "a", "c"].into_iter()),
            ["a", "b"]
        );
        controller.reserve();
        controller.stop().await;
        server.abort();
    }

    /// After one follow on a run of more than 50 songs Soloist holds 49 and
    /// the queue's run is 50 again: that is still the same list, so the next
    /// transition stays gapless instead of restarting.
    #[tokio::test]
    async fn a_run_longer_than_the_cap_still_follows_after_the_first_song() {
        let songs: Vec<String> = (0..60).map(|id| format!("spotify:track:{id}")).collect();
        let fake = fake_playing(&songs[0]);
        let (controller, server) = mixed_over(&fake, &songs, true).await;
        fake.lock().unwrap().uri = songs[1].clone();
        wait_until(&controller, |playing| {
            playing.queue.current().uri() == songs[1]
        })
        .await;
        {
            let guard = controller.0.lock().await;
            let playing = guard.as_ref().unwrap();
            assert_eq!(playing.held.len(), RUN_AHEAD - 1);
            assert_eq!(playing.run_ahead().len(), RUN_AHEAD);
            assert!(!playing.hold(), "the held songs are the start of the run");
            assert!(playing.follows_by_skip());
        }
        assert_eq!(fake.lock().unwrap().repeat, "off");
        controller.reserve();
        controller.stop().await;
        server.abort();
    }

    /// A song queued while Soloist moves on to the next held song: the queue
    /// follows Soloist there, keeps the queued song next, and the session
    /// goes on instead of stopping as playback "changed outside Spotifast".
    #[tokio::test]
    async fn a_song_queued_during_a_transition_resyncs_instead_of_stopping() {
        let songs: Vec<String> = (0..4).map(|id| format!("spotify:track:{id}")).collect();
        let fake = fake_playing(&songs[0]);
        let (controller, server) = mixed_over(&fake, &songs, true).await;
        let Some(ApiResponse::QueueAdded { result: Ok(()), .. }) = controller
            .dispatch(&ApiRequest::AddToQueue {
                uri: "spotify:track:queued".into(),
                item: None,
                device_id: Some("test".into()),
                label: "queued".into(),
            })
            .await
        else {
            panic!("could not queue");
        };
        // Soloist had already moved to the song its old list held next.
        fake.lock().unwrap().uri = songs[1].clone();
        wait_until(&controller, |playing| {
            playing.queue.current().uri() == songs[1]
        })
        .await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let guard = controller.0.lock().await;
        let playing = guard.as_ref().expect("the session must go on");
        assert_eq!(
            playing
                .queue
                .upcoming()
                .map(PlayableItem::uri)
                .collect::<Vec<_>>(),
            ["spotify:track:queued", songs[2].as_str(), songs[3].as_str()]
        );
        assert!(
            playing.repeat_track_set,
            "this song is held for the new list"
        );
        drop(guard);
        controller.reserve();
        controller.stop().await;
        server.abort();
    }

    /// A song Soloist never starts is retried once, then skipped; the
    /// session carries on with the next song instead of ending.
    #[tokio::test]
    async fn a_song_soloist_never_starts_is_skipped_not_fatal() {
        let songs: Vec<String> = ["a", "bad", "c"]
            .map(|id| format!("spotify:track:{id}"))
            .to_vec();
        let fake = fake_playing(&songs[0]);
        fake.lock().unwrap().refuse = Some("spotify:track:bad");
        let (controller, server) = mixed_over(&fake, &songs, false).await;
        let response = controller
            .dispatch(&remote(RemoteAction::Next, false, ""))
            .await;
        let Some(ApiResponse::Remote { result: Ok(()), .. }) = response else {
            panic!("Next must not fail over a song that is slow to start");
        };
        wait_until(&controller, |playing| {
            playing.queue.current().uri() == songs[2] && playing.confirmed
        })
        .await;
        assert_eq!(fake.lock().unwrap().uri, songs[2]);
        controller.reserve();
        controller.stop().await;
        server.abort();
    }

    /// Soloist can report the state from before a Pause for a moment; that
    /// must not turn Pause back into playing.
    #[tokio::test]
    async fn a_stale_report_right_after_pause_does_not_undo_it() {
        let songs: Vec<String> = (0..3).map(|id| format!("spotify:track:{id}")).collect();
        let fake = fake_playing(&songs[0]);
        let (controller, server) = mixed_over(&fake, &songs, false).await;
        controller
            .dispatch(&remote(RemoteAction::Pause, false, ""))
            .await
            .unwrap();
        // The fake keeps reporting "playing", as a lagging Soloist would.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(!controller.0.lock().await.as_ref().unwrap().playing);
        controller.reserve();
        controller.stop().await;
        server.abort();
    }

    async fn wait_until(controller: &Controller, done: impl Fn(&Playing) -> bool) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if controller.0.lock().await.as_ref().is_some_and(&done) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the mixed queue did not reach the expected state");
    }

    /// Soloist holds the Spotify songs ahead, so the phone shows them and
    /// can skip through them. The queue follows Soloist there, takes up a
    /// shuffle tapped on the phone, and holds the song once a removal means
    /// Soloist's list is out of date.
    #[tokio::test]
    async fn the_queue_follows_soloist_through_the_songs_it_holds() {
        let fake = Arc::new(std::sync::Mutex::new(FakeSoloist {
            uri: "spotify:track:initial".into(),
            repeat: "off",
            ..Default::default()
        }));
        let (port, server) = fake_soloist(Arc::clone(&fake)).await;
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
        let songs = ["a", "b", "c", "d"].map(|id| format!("spotify:track:{id}"));
        controller
            .start(Start {
                items: songs.iter().map(|uri| item_from_uri(uri)).collect(),
                request: &PlayRequest::default(),
                shuffle: false,
                config: &config,
                soloist: soloist.clone(),
                cancelled: receiver.clone(),
                notify: Arc::new(|_| {}),
                ticket: controller.reserve(),
                session: None,
            })
            .await
            .unwrap();
        {
            let mut guard = controller.0.lock().await;
            let playing = guard.as_mut().unwrap();
            // Without a session the song plays alone, held on repeat.
            assert!(playing.held.is_empty());
            assert!(playing.repeat_track_set);
            assert_eq!(fake.lock().unwrap().repeat, "track");
            // As if the list had been handed over the session.
            playing.held = playing.run_ahead();
            assert!(!playing.hold());
            playing.sync_hold().await.unwrap();
            assert_eq!(fake.lock().unwrap().repeat, "off");
        }
        wait_until(&controller, |playing| playing.confirmed).await;

        // The phone skips two songs ahead.
        fake.lock().unwrap().uri = songs[2].clone();
        wait_until(&controller, |playing| {
            playing.queue.current().uri() == songs[2]
        })
        .await;
        {
            let guard = controller.0.lock().await;
            let playing = guard.as_ref().unwrap();
            assert_eq!(playing.held, [songs[3].clone()]);
            assert_eq!(
                playing
                    .queue
                    .upcoming()
                    .map(PlayableItem::uri)
                    .collect::<Vec<_>>(),
                [songs[3].as_str()]
            );
            assert!(!playing.repeat_track_set, "Soloist carries on by itself");
        }

        // Removing what Soloist holds next makes it hold this song instead.
        let Some(ApiResponse::QueueRemoved { result: Ok(()) }) = controller
            .dispatch(&ApiRequest::RemoveFromQueue {
                rows: vec![(0, songs[3].clone())],
                by_hand: 0,
                device_id: Some("test".into()),
            })
            .await
        else {
            panic!("removal failed");
        };
        assert_eq!(fake.lock().unwrap().repeat, "track");
        {
            let guard = controller.0.lock().await;
            let playing = guard.as_ref().unwrap();
            assert_eq!(playing.queue.upcoming().count(), 0);
        }
        // A row that no longer holds its song is refused.
        let Some(ApiResponse::QueueRemoved { result: Err(_) }) = controller
            .dispatch(&ApiRequest::RemoveFromQueue {
                rows: vec![(0, songs[3].clone())],
                by_hand: 0,
                device_id: Some("test".into()),
            })
            .await
        else {
            panic!("a stale removal must fail");
        };

        // Shuffle tapped on the phone, once Soloist showed what it was told,
        // turns this queue's shuffle on, and Soloist's own goes back off.
        wait_until(&controller, |playing| playing.options_seen).await;
        controller.0.lock().await.as_mut().unwrap().options_sent = Instant::now() - OPTIONS_SETTLE;
        fake.lock().unwrap().shuffle = true;
        wait_until(&controller, |playing| playing.shuffle).await;
        assert!(!fake.lock().unwrap().shuffle);

        // Repeat chosen on the phone is the listener's repeat.
        wait_until(&controller, |playing| playing.options_seen).await;
        controller.0.lock().await.as_mut().unwrap().options_sent = Instant::now() - OPTIONS_SETTLE;
        fake.lock().unwrap().repeat = "context";
        wait_until(&controller, |playing| {
            playing.queue.repeat == Repeat::Context
        })
        .await;
        assert_eq!(
            fake.lock().unwrap().repeat,
            "track",
            "Soloist holds the last song"
        );

        controller.reserve();
        controller.stop().await;
        server.abort();
    }

    /// A mixed playlist started while Spotify remembers shuffle on for the
    /// account, as when the playlist before was shuffled on Soloist: the play
    /// puts that shuffle back after Soloist was told off. Soloist reporting it
    /// is no tap on the phone. The queue keeps the shuffle the listener chose
    /// and Soloist is told off again; a later tap still counts.
    #[tokio::test]
    async fn a_play_that_puts_the_accounts_shuffle_back_is_not_a_tap() {
        let songs: Vec<String> = (0..10).map(|id| format!("spotify:track:{id}")).collect();
        let fake = fake_playing(&songs[0]);
        fake.lock().unwrap().account_shuffle = true;
        let (controller, server) = mixed_over(&fake, &songs, true).await;
        controller.0.lock().await.as_mut().unwrap().shuffle(true);
        wait_until(&controller, |playing| playing.options_seen).await;
        assert!(
            !fake.lock().unwrap().shuffle,
            "told off once the song plays"
        );

        // Long after, Soloist still or again reports the account's shuffle
        // before it has shown the one it was told.
        for _ in 0..3 {
            {
                let mut guard = controller.0.lock().await;
                let playing = guard.as_mut().unwrap();
                playing.options_seen = false;
                playing.options_sent = Instant::now() - OPTIONS_SETTLE;
            }
            fake.lock().unwrap().shuffle = true;
            wait_until(&controller, |playing| playing.options_seen).await;
            assert!(!fake.lock().unwrap().shuffle, "told off again");
            let guard = controller.0.lock().await;
            assert!(
                guard.as_ref().unwrap().shuffle,
                "the listener's shuffle stays"
            );
        }

        // A tap on the phone once Soloist showed shuffle off is the listener's.
        controller.0.lock().await.as_mut().unwrap().options_sent = Instant::now() - OPTIONS_SETTLE;
        fake.lock().unwrap().shuffle = true;
        wait_until(&controller, |playing| !playing.shuffle).await;

        controller.reserve();
        controller.stop().await;
        server.abort();
    }

    /// The list handed to Soloist names the playlist, so the phone shows
    /// "Playing from" it, yet holds only the songs before the next local file.
    /// A lone song before a local file is a one-song list from the playlist;
    /// with no listed context, the old anonymous list or lone play stands.
    #[test]
    fn the_list_handed_to_soloist_names_its_playlist_but_not_its_local_files() {
        let after = upcoming_run(
            "spotify:track:a",
            [
                "spotify:track:b",
                "spotify:track:c",
                "spotify:local:x",
                "spotify:track:d",
            ]
            .into_iter(),
        );
        let body = run_command(
            "spotify:track:a",
            &after,
            Some("spotify:playlist:mixed"),
            Some("Mixed"),
        )
        .unwrap();
        let context = &body["command"]["context"];
        assert_eq!(context["uri"], "spotify:playlist:mixed");
        assert_eq!(context["url"], "");
        assert_eq!(context["metadata"]["context_description"], "Mixed");
        assert_eq!(
            context["pages"][0]["tracks"],
            json!([{"uri": "spotify:track:a"}, {"uri": "spotify:track:b"}, {"uri": "spotify:track:c"}])
        );
        assert_eq!(
            body["command"]["options"]["skip_to"],
            json!({"track_uri": "spotify:track:a"})
        );

        let lone =
            run_command("spotify:track:a", &[], Some("spotify:playlist:mixed"), None).unwrap();
        assert_eq!(lone["command"]["context"]["uri"], "spotify:playlist:mixed");
        assert_eq!(
            lone["command"]["context"]["pages"][0]["tracks"],
            json!([{"uri": "spotify:track:a"}])
        );

        // No context, or one Spotify's apps cannot show: unchanged.
        for context in [
            None,
            Some("spotify:local:x"),
            Some("spotify:track:a"),
            Some(crate::local_library::URI),
        ] {
            assert!(run_command("spotify:track:a", &[], context, None).is_none());
            let list = run_command("spotify:track:a", &after, context, Some("Mixed")).unwrap();
            assert_eq!(list["command"]["context"]["uri"], "");
            assert_eq!(list["command"]["context"]["metadata"], json!({}));
            assert_eq!(
                list["command"]["context"]["pages"][0]["tracks"]
                    .as_array()
                    .unwrap()
                    .len(),
                3
            );
        }
    }

    /// Soloist now reports the playlist it was handed as its context. That is
    /// still this mixed queue: it follows the songs, stays running, and its own
    /// state keeps naming the playlist for the queue's "Playing from".
    #[tokio::test]
    async fn soloist_reporting_the_playlist_context_is_still_the_mixed_queue() {
        let fake = Arc::new(std::sync::Mutex::new(FakeSoloist {
            uri: "spotify:track:initial".into(),
            repeat: "off",
            context: Some("spotify:playlist:mixed"),
            ..Default::default()
        }));
        let (port, server) = fake_soloist(Arc::clone(&fake)).await;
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
        let songs = ["a", "b", "c"].map(|id| format!("spotify:track:{id}"));
        let request = PlayRequest {
            context_name: Some("Mixed".into()),
            ..PlayRequest::context("spotify:playlist:mixed")
        };
        controller
            .start(Start {
                items: songs.iter().map(|uri| item_from_uri(uri)).collect(),
                request: &request,
                shuffle: false,
                config: &config,
                soloist: soloist.clone(),
                cancelled: receiver.clone(),
                notify: Arc::new(|_| {}),
                ticket: controller.reserve(),
                session: None,
            })
            .await
            .unwrap();
        {
            let mut guard = controller.0.lock().await;
            let playing = guard.as_mut().unwrap();
            assert_eq!(playing.context_name.as_deref(), Some("Mixed"));
            playing.held = playing.run_ahead();
            playing.sync_hold().await.unwrap();
        }
        wait_until(&controller, |playing| playing.confirmed).await;
        assert_eq!(
            soloist.playback().await.unwrap().context.unwrap().uri,
            "spotify:playlist:mixed"
        );

        // The phone skips ahead within the playlist Soloist reports.
        fake.lock().unwrap().uri = songs[1].clone();
        wait_until(&controller, |playing| {
            playing.queue.current().uri() == songs[1]
        })
        .await;
        let Some(ApiResponse::PlaybackState {
            result: Ok(Some(state)),
            ..
        }) = controller
            .dispatch(&ApiRequest::PlaybackState { seq: 1 })
            .await
        else {
            panic!("the mixed queue stopped answering");
        };
        assert_eq!(state.context.unwrap().uri, "spotify:playlist:mixed");
        assert_eq!(state.item.unwrap().uri(), songs[1]);

        controller.reserve();
        assert!(controller.stop().await, "the mixed queue was still running");
        server.abort();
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

    /// The player reads the folder when it starts, so a song added since
    /// plays only from a new one, started by the first local song after a
    /// scan. Nothing sounds: the songs are loaded paused.
    #[tokio::test]
    async fn a_local_song_after_a_scan_plays_from_a_new_player() {
        let folder = std::env::temp_dir().join(format!("spotifast-rescan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        // Adds a tagged, silent file and answers the URI it plays for.
        let add = |title: &str| {
            let file = folder.join(format!("{title}.mp3"));
            let tag = crate::local_tags::tests::title(title);
            let mut mp3 = crate::local_tags::tests::mp3_with(&[tag]);
            // About two seconds: the length of a file of a few frames cannot
            // be told, and the scan leaves it out.
            let frames = mp3.split_off(mp3.len() - 4 * 417);
            mp3.extend(frames.repeat(20));
            std::fs::write(&file, mp3).unwrap();
            librespot_playback::local_file::create_local_file_lookup(std::slice::from_ref(&folder))
                .iter()
                .find(|(_, path)| *path == file)
                .map(|(uri, _)| uri.to_uri())
                .expect("the file is found")
        };
        async fn loads(files: &LocalDecoder) {
            tokio::time::timeout(Duration::from_secs(10), async {
                while files.state().playback != Playback::Paused {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("the player has the file");
        }
        let config = crate::app::engine_config(
            &crate::paths::AppDirs {
                config: "test".into(),
                state: "test".into(),
                cache: "test".into(),
            },
            &crate::settings::Settings {
                local_files_folder: Some(folder.to_string_lossy().into_owned()),
                ..Default::default()
            },
            crate::settings::ProxyConfig::Off,
            crate::vis::AudioTap::new(),
            crate::eq::shared(),
        );
        let controller = Controller::default();
        let mut files = LocalDecoder::new(&config, Arc::clone(&controller.3));
        let first = add("First");
        files.load(&first, 0, false).unwrap();
        loads(&files).await;

        let second = add("Second");
        controller.files_scanned();
        assert!(
            files.state().playback == Playback::Paused,
            "a scan leaves the song that is on alone"
        );
        files.stop_and_wait(false).await.unwrap();
        files.load(&second, 0, false).unwrap();
        loads(&files).await;
        files.stop();
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn queued_episode_retains_its_kind_and_identity() {
        let item = item_from_uri("spotify:episode:example");
        assert!(matches!(item, PlayableItem::Episode(ref episode) if episode.id == "example"));
    }
}
