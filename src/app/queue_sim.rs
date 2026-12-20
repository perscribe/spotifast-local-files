//! Plays thousands of made-up listening sessions against the real [`App`] and
//! checks the promises in `docs/_reference/queue.md` after every answer.
//!
//! The app runs without a window or a network. A model player stands behind
//! it and owns the truth; what the app sends changes the model after a delay,
//! and what the model says comes back late, out of order, or not at all.
//! Time is simulated: the session stops its thread's clock
//! ([`crate::clock`]) and moves it on by hand, so no moment depends on how
//! long the computer takes to run it.
//!
//! Three players are modelled:
//!
//! - the built-in player, after librespot's `ConnectState` (the revision in
//!   `Cargo.lock`), including a context song that Previous puts back in front
//!   of the queued songs;
//! - an ordinary Soloist, assumed to follow the same rules except that queued
//!   songs always stay first, and to play a list to its end and pause there;
//! - the mixed queue, which is `crate::mixed_queue` itself, driven as
//!   `mixed_playback::Controller` drives it.
//!
//! With Soloist there is a phone as well, which playback moves to and from.
//! The account has one queue: it goes along, and a song for either device
//! ends up in it, as the Web API describes it. Other apps queue songs of their
//! own, Spotify holds additions back for up to two minutes when asked too
//! much, and it names one song by another link than it was queued by.
//!
//! Also assumed: Autoplay is off, every song can be played, and Spotify lists
//! at most the next 20 songs. A mixed start takes Soloist's queued songs with
//! it and leaves none behind.
//!
//! Long runs still find a few sessions in ten thousand that fail. They need
//! changes within the same second, mostly with one song both queued by hand
//! and next in the playlist, which no answer of Spotify's tells apart. Where
//! another app's song and one of ours cannot be told from the playlist's, only
//! the list has to come right, not the line below Playing next.
//!
//! With `QUEUE_SIM_UNDONE=1` the sessions also hold what may undo a choice:
//! Spotify's answers lag behind a play and tell of the moment before it, a
//! play brings back the Shuffle Spotify remembers for the account, a phone
//! taps Shuffle or Repeat, and the heart answers come in any order. Nothing
//! the listener chose (Shuffle, Repeat, the song and context started, the
//! heart) may then go back by itself, and once things settle the app shows
//! the Shuffle and Repeat the player plays. A tap on the phone is a change
//! of its own, which the app takes on.
//!
//! `QUEUE_SIM_SESSIONS`, `QUEUE_SIM_SEED` and `QUEUE_SIM_MODE` ("built-in",
//! "soloist" or "mixed") run more sessions, or one seed again.
//! `QUEUE_SIM_SHARDS` splits the sessions into that many shards, and
//! `QUEUE_SIM_SHARD` (from 0) runs one of them, for parallel jobs.
//! `QUEUE_SIM_SHRINK=0` reports failing seeds without shrinking them, to
//! count them:
//!
//! ```text
//! QUEUE_SIM_SESSIONS=100000 cargo test --lib queue_sim
//! QUEUE_SIM_SEED=1234 QUEUE_SIM_SESSIONS=1 cargo test --lib queue_sim
//! QUEUE_SIM_SESSIONS=100000 QUEUE_SIM_SHARDS=20 QUEUE_SIM_SHARD=3 cargo test --lib queue_sim
//! ```

use super::*;
use crate::api::ApiError;
use crate::api::models::Context;
use crate::mixed_queue::{Queue as Line, Repeat};
use crate::player::{LocalTrack, QueueFollower, QueueLine};

/// Songs are named by links that live as long as the test.
type Song = &'static str;

const LENGTH_MS: u32 = 180_000;
/// The least time librespot takes over one command: it waits for Spotify
/// to take each before the next.
const ENGINE_MS: u64 = 60;
/// How many rows Spotify lists.
const LISTED: usize = 20;
/// librespot holds this many songs ahead, and this many behind.
const AHEAD: usize = 80;
const BEHIND: usize = 10;

const LOCAL_ONE: Song = "spotify:local:Artist:Album:One:180";
const LOCAL_TWO: Song = "spotify:local:Artist:Album:Two:180";

/// Queued as the first, listed and played as the second.
const RELINKED: Song = "spotify:track:x5";
const RELINKED_HERE: Song = "spotify:track:x5here";

/// What other apps queue.
const GUESTS: [Song; 4] = [
    "spotify:track:g1",
    "spotify:track:g2",
    "spotify:track:g3",
    "spotify:track:g4",
];

const OWN: &str = "own";
const PHONE: &str = "phone";
/// A press leaves the app within two seconds, and the frame after them.
const PRESS_WAITS: u64 = 2_000 + 750;
/// For how long after a play Spotify's answers may tell of the moment
/// before it.
const STALE_FOR: u64 = 2_500;
/// How long Spotify takes to remember the account's Shuffle.
const REMEMBERED_AFTER: u64 = 60_000;

const PLAYLIST: Song = "spotify:playlist:long";
const REPEATS: Song = "spotify:playlist:repeats";
const SINGLE: Song = "spotify:playlist:single";
const ALBUM: Song = "spotify:album:album";
const MIXED: Song = "spotify:playlist:mixed";
const MIXED_REPEATS: Song = "spotify:playlist:mixedrepeats";

const CONTEXTS: [(Song, &[Song]); 6] = [
    (
        PLAYLIST,
        &[
            "spotify:track:a1",
            "spotify:track:a2",
            "spotify:track:a3",
            "spotify:track:a4",
            "spotify:track:a5",
            "spotify:track:a6",
            "spotify:track:a7",
        ],
    ),
    (
        REPEATS,
        &[
            "spotify:track:b1",
            "spotify:track:b2",
            "spotify:track:b1",
            "spotify:track:b3",
        ],
    ),
    (SINGLE, &["spotify:track:c1"]),
    (
        ALBUM,
        &["spotify:track:d1", "spotify:track:d2", "spotify:track:d3"],
    ),
    (
        MIXED,
        &[
            LOCAL_ONE,
            "spotify:track:m1",
            "spotify:track:m2",
            LOCAL_TWO,
            "spotify:track:m3",
            "spotify:track:m4",
        ],
    ),
    (
        MIXED_REPEATS,
        &[
            "spotify:track:n1",
            LOCAL_ONE,
            "spotify:track:n1",
            "spotify:track:n2",
        ],
    ),
];

/// What gets queued by hand: songs from nowhere else, then songs the
/// contexts hold too, then local files.
const QUEUED: [Song; 10] = [
    "spotify:track:x1",
    "spotify:track:x2",
    "spotify:track:x3",
    "spotify:track:x4",
    "spotify:track:a2",
    "spotify:track:b1",
    "spotify:track:d2",
    "spotify:track:m2",
    LOCAL_ONE,
    LOCAL_TWO,
];

fn known(uri: &str) -> Song {
    if uri == RELINKED_HERE {
        return RELINKED;
    }
    CONTEXTS
        .iter()
        .flat_map(|(context, songs)| std::iter::once(context).chain(songs.iter()))
        .chain(&QUEUED)
        .chain(&GUESTS)
        .chain([&RELINKED])
        .copied()
        .find(|song| *song == uri)
        .unwrap_or_else(|| panic!("the app named {uri}, which nothing holds"))
}

fn songs_of(context: &str) -> &'static [Song] {
    CONTEXTS
        .iter()
        .find(|(uri, _)| *uri == context)
        .map_or(&[], |(_, songs)| songs)
}

fn is_local(song: &str) -> bool {
    song.starts_with(LOCAL_URI_PREFIX)
}

fn mine(songs: &[Song]) -> Vec<Song> {
    let mine = songs.iter().filter(|song| !GUESTS.contains(song));
    mine.copied().collect()
}

/// A song as Spotify names it.
fn answered(song: Song) -> PlayableItem {
    if song != RELINKED {
        return item(song);
    }
    let mut item = item(RELINKED_HERE);
    if let PlayableItem::Track(track) = &mut item {
        track.linked_from = Some(crate::api::models::LinkedTrack {
            uri: RELINKED.into(),
            ..Default::default()
        });
    }
    item
}

fn item(song: &str) -> PlayableItem {
    let mut item = crate::mixed_playback::item_from_uri(song);
    if let PlayableItem::Track(track) = &mut item {
        track.duration_ms = LENGTH_MS;
    }
    item
}

/// A song without its common beginning, for reading.
fn short(song: &str) -> &str {
    song.rsplit(':')
        .find(|part| part.parse::<u32>().is_err())
        .unwrap_or(song)
}

fn shorts<S: AsRef<str>>(songs: &[S]) -> String {
    let songs: Vec<&str> = songs.iter().map(|song| short(song.as_ref())).collect();
    format!("[{}]", songs.join(" "))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    BuiltIn,
    Soloist,
    Mixed,
}

#[derive(Clone)]
struct Dice(u64);

impl Dice {
    fn new(seed: u64) -> Self {
        // Neighbouring seeds must not start alike.
        let mut dice = Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        for _ in 0..4 {
            dice.roll();
        }
        dice
    }

    fn roll(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 11
    }

    fn below(&mut self, limit: usize) -> usize {
        (self.roll() % limit.max(1) as u64) as usize
    }

    fn one_in(&mut self, odds: usize) -> bool {
        self.below(odds) == 0
    }

    fn deal<T>(&mut self, rows: &mut [T]) {
        for at in (1..rows.len()).rev() {
            rows.swap(at, self.below(at + 1));
        }
    }

    /// Most answers are quick, some take seconds.
    fn delay(&mut self) -> u64 {
        (match self.below(20) {
            0..=12 => 10 + self.below(150),
            13..=18 => 150 + self.below(1_200),
            _ => 1_400 + self.below(1_500),
        }) as u64
    }
}

// The model players

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum From {
    /// The song's place in its playlist, album or list.
    Context(usize),
    Hand,
    /// Where a repeated context starts over. Never shown.
    Lap,
}

#[derive(Clone, Copy, Debug)]
struct Slot {
    song: Song,
    from: From,
}

/// Spotify's own queue, as librespot keeps it.
#[derive(Clone, Default)]
struct Spotify {
    /// Whether queued songs stay ahead of a song Previous left. librespot
    /// puts that song in front of them.
    queued_first: bool,
    context: Option<Song>,
    original: Vec<Song>,
    /// The context in the order it plays.
    order: Vec<Slot>,
    /// The song a shuffle started with, which its first lap leaves out.
    first: Option<Song>,
    fill: usize,
    next: Vec<Slot>,
    behind: Vec<Slot>,
    current: Option<Slot>,
    shuffle: bool,
    repeat_context: bool,
    repeat_track: bool,
}

impl Spotify {
    fn queued(&self) -> usize {
        self.next
            .iter()
            .take_while(|slot| slot.from == From::Hand)
            .count()
    }

    fn fill_up(&mut self) {
        let mut lap = 0;
        while self.next.len() < AHEAD {
            match self.order.get(self.fill) {
                Some(slot) if lap == 0 && self.first == Some(slot.song) => self.fill += 1,
                Some(slot) => {
                    self.next.push(*slot);
                    self.fill += 1;
                }
                None if self.repeat_context && !self.order.is_empty() => {
                    self.next.push(Slot {
                        song: "",
                        from: From::Lap,
                    });
                    self.fill = 0;
                    lap += 1;
                }
                None => break,
            }
        }
    }

    fn clear_ahead(&mut self) {
        self.next.truncate(self.queued());
    }

    fn unshuffle(&mut self) {
        self.order = self
            .original
            .iter()
            .enumerate()
            .map(|(at, song)| Slot {
                song,
                from: From::Context(at),
            })
            .collect();
        self.first = None;
        self.fill = 0;
    }

    /// Carries on from this place of the context.
    fn settle_at(&mut self, at: usize) {
        self.fill = at + 1;
        let stays = self
            .current
            .is_some_and(|slot| slot.from == From::Hand || self.first == Some(slot.song));
        if !stays {
            self.current = self.order.get(at).copied();
        }
        self.behind = self.order[..at.min(self.order.len())].to_vec();
        let extra = self.behind.len().saturating_sub(BEHIND);
        self.behind.drain(..extra);
        self.clear_ahead();
        self.fill_up();
    }

    fn deal(&mut self, dice: &mut Dice) {
        self.behind.clear();
        self.clear_ahead();
        self.unshuffle();
        dice.deal(&mut self.order);
        if let Some(current) = self.current {
            if let Some(at) = self.order.iter().position(|slot| slot.song == current.song) {
                self.order.swap(0, at);
            }
            self.first = Some(current.song);
        }
        self.fill_up();
    }

    fn set_shuffle(&mut self, on: bool, dice: &mut Dice) {
        self.shuffle = on;
        if on {
            self.deal(dice);
            return;
        }
        self.unshuffle();
        let Some(current) = self.current else {
            return;
        };
        let at = match current.from {
            From::Context(at) => Some(at),
            _ => self.order.iter().position(|slot| slot.song == current.song),
        };
        if let Some(at) = at {
            self.settle_at(at);
        } else if self.queued_first {
            // A queued song from outside the context plays: assume the
            // context starts over after it.
            self.clear_ahead();
            self.fill_up();
        }
    }

    fn set_repeat(&mut self, mode: RepeatMode) {
        self.repeat_track = mode == RepeatMode::Track;
        let context = mode == RepeatMode::Context;
        self.repeat_context = context;
        let Some(current) = self.current else {
            return;
        };
        if let Some(at) = self.order.iter().position(|slot| slot.song == current.song) {
            self.settle_at(at);
        } else {
            // The laps ahead come and go with the mode. librespot keeps those
            // it has already dealt when a song from outside the context
            // plays, which the app cannot see.
            if !context && let Some(lap) = self.next.iter().position(|s| s.from == From::Lap) {
                self.next.truncate(lap);
                self.fill = self.order.len();
            }
            self.fill_up();
        }
    }

    fn load(
        &mut self,
        context: Option<Song>,
        songs: Vec<Song>,
        start: Option<usize>,
        (shuffle, repeat): (bool, RepeatMode),
        dice: &mut Dice,
    ) {
        self.context = context;
        self.original = songs;
        self.unshuffle();
        self.clear_ahead();
        self.shuffle = shuffle;
        self.repeat_context = repeat == RepeatMode::Context;
        self.repeat_track = repeat == RepeatMode::Track;
        let start = start
            .filter(|at| *at < self.order.len())
            .unwrap_or_else(|| {
                if shuffle {
                    dice.below(self.order.len())
                } else {
                    0
                }
            });
        self.current = self.order.get(start).copied();
        if shuffle {
            self.deal(dice);
        } else {
            self.settle_at(start);
        }
    }

    fn advance(&mut self) -> bool {
        self.repeat_track = false;
        if self.queued_first && self.next.iter().all(|slot| slot.from == From::Lap) {
            return false;
        }
        if let Some(old) = self.current.take().filter(|slot| slot.from != From::Hand) {
            self.behind.push(old);
        }
        while !self.next.is_empty() {
            let slot = self.next.remove(0);
            if slot.from == From::Lap {
                self.behind.push(slot);
            } else {
                self.current = Some(slot);
                break;
            }
        }
        let extra = self.behind.len().saturating_sub(BEHIND);
        self.behind.drain(..extra);
        if self.current.is_none() {
            return false;
        }
        self.fill_up();
        true
    }

    /// `false` when nothing came before.
    fn back(&mut self) -> bool {
        while self.queued_first && self.behind.last().is_some_and(|s| s.from == From::Lap) {
            self.behind.pop();
        }
        if self.queued_first && self.behind.is_empty() {
            return false;
        }
        if let Some(old) = self.current.take().filter(|slot| slot.from != From::Hand) {
            let at = if self.queued_first { self.queued() } else { 0 };
            self.next.insert(at, old);
        }
        if let Some(lap) = self.behind.pop_if(|slot| slot.from == From::Lap) {
            self.next.insert(0, lap);
        }
        // Taking out a whole lap leaves two marks in a row, and librespot
        // would go back to a mark. Assumed here: to the song before it.
        while self.behind.last().is_some_and(|s| s.from == From::Lap) {
            self.behind.pop();
        }
        self.next.truncate(AHEAD);
        let Some(previous) = self.behind.pop() else {
            return false;
        };
        self.fill_up();
        self.current = Some(previous);
        true
    }

    fn queue(&mut self, song: Song) {
        let at = self.queued();
        let from = From::Hand;
        self.next.insert(at, Slot { song, from });
        self.next.truncate(AHEAD);
    }

    fn clear_queued(&mut self) {
        self.next.retain(|slot| slot.from != From::Hand);
        self.fill_up();
    }

    fn remove(&mut self, index: usize, song: Song) {
        let at = self
            .next
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.from != From::Lap)
            .nth(index)
            .map(|(at, _)| at);
        if let Some(at) = at
            && self.next[at].song == song
        {
            self.next.remove(at);
            self.fill_up();
        }
    }

    fn jump(&mut self, index: usize, song: Song) -> bool {
        let rows: Vec<Slot> = self.rows().collect();
        let songs: Vec<Song> = rows.iter().map(|slot| slot.song).collect();
        let moved = crate::mixed_queue::moved_up(&[(index, song)], &songs);
        let moved = moved.first().copied();
        let Some(index) = moved.or_else(|| songs.iter().position(|row| *row == song)) else {
            return false;
        };
        for skipped in &rows[..index] {
            self.remove(0, skipped.song);
        }
        self.advance()
    }

    /// What librespot reports of its queue.
    fn line(&self) -> QueueLine {
        let before = self.behind.iter().filter(|slot| slot.from != From::Lap);
        let queued = self.next.iter().filter(|slot| slot.from == From::Hand);
        QueueLine {
            before: before.count(),
            lap: self.behind.last().is_some_and(|s| s.from == From::Lap),
            from_queue: self.current.is_some_and(|s| s.from == From::Hand),
            queued: queued.map(|slot| slot.song.into()).collect(),
        }
    }

    fn rows(&self) -> impl Iterator<Item = Slot> + '_ {
        self.next
            .iter()
            .copied()
            .filter(|slot| slot.from != From::Lap)
    }
}

#[derive(Clone, Copy, Debug)]
struct Row {
    song: Song,
    hand: bool,
}

/// The mixed queue as its controller runs it.
struct MixedPlayer {
    line: Line<Row>,
    /// Which start this is, and its playlist as the queue started.
    ticket: u64,
    songs: std::sync::Arc<[PlayableItem]>,
    context: Option<Song>,
    shuffle: bool,
    finished: bool,
}

impl MixedPlayer {
    fn set_shuffle(&mut self, on: bool, dice: &mut Dice) {
        let line = self.line.line();
        let order = if on {
            line.shuffled(|order| dice.deal(order))
        } else {
            line.unshuffled()
        };
        if self.line.reorder(order) {
            self.shuffle = on;
        }
    }
}

/// What a player says about itself.
#[derive(Clone, Debug, Default, PartialEq)]
struct Told {
    current: Option<Song>,
    context: Option<Song>,
    /// Every row ahead, and whether it was queued by hand.
    rows: Vec<(Song, bool)>,
    shuffle: bool,
    repeat: RepeatMode,
    playing: bool,
}

impl Told {
    /// What the listener queued here and still waits.
    fn hand(&self) -> Vec<Song> {
        let queued = self.rows.iter().filter(|(_, hand)| *hand);
        mine(&queued.map(|(song, _)| *song).collect::<Vec<_>>())
    }

    fn listed(&self) -> Vec<Song> {
        let rows = self.rows.iter().take(LISTED);
        rows.map(|(song, _)| *song).collect()
    }

    /// The queued rows at the top.
    fn queued(&self) -> usize {
        self.rows.iter().take_while(|(_, hand)| *hand).count()
    }
}

struct Player {
    /// The Connect device that plays.
    device: &'static str,
    spotify: Spotify,
    mixed: Option<MixedPlayer>,
    playing: bool,
    position: u32,
    since: u64,
}

impl Player {
    fn new(mode: Mode) -> Self {
        Self {
            device: OWN,
            spotify: Spotify {
                queued_first: mode != Mode::BuiltIn,
                ..Spotify::default()
            },
            mixed: None,
            playing: false,
            position: 0,
            since: 0,
        }
    }

    fn position(&self, now: u64) -> u32 {
        if self.playing {
            (self.position + (now - self.since) as u32).min(LENGTH_MS - 1_000)
        } else {
            self.position
        }
    }

    fn at(&mut self, position: u32, now: u64) {
        self.position = position;
        self.since = now;
    }

    fn told(&self) -> Told {
        if let Some(mixed) = &self.mixed {
            let upcoming = mixed.line.upcoming();
            return Told {
                current: Some(mixed.line.current().song),
                context: mixed.context,
                rows: upcoming.map(|row| (row.song, row.hand)).collect(),
                shuffle: mixed.shuffle,
                repeat: match mixed.line.repeat {
                    Repeat::Off => RepeatMode::Off,
                    Repeat::Context => RepeatMode::Context,
                    Repeat::Track => RepeatMode::Track,
                },
                playing: self.playing,
            };
        }
        let spotify = &self.spotify;
        Told {
            current: spotify.current.map(|slot| slot.song),
            context: spotify.context,
            rows: spotify
                .rows()
                .map(|slot| (slot.song, slot.from == From::Hand))
                .collect(),
            shuffle: spotify.shuffle,
            repeat: if spotify.repeat_track {
                RepeatMode::Track
            } else if spotify.repeat_context {
                RepeatMode::Context
            } else {
                RepeatMode::Off
            },
            playing: self.playing,
        }
    }
}

// The app's side

/// The app as it opens on what `root` holds, signed in, with the queue panel
/// on show and its player there.
fn open(mode: Mode, root: &std::path::Path) -> App {
    use crate::soloist::{Status, Update};
    let mut app = App::new(
        &Waker::default(),
        AppDirs {
            config: root.join("config"),
            state: root.join("state"),
            cache: root.join("cache"),
        },
        Settings {
            check_for_updates: false,
            soloist_enabled: mode != Mode::BuiltIn,
            ..Settings::default()
        },
        AppOptions {
            media_controls: false,
            restore_sign_in: false,
            tray: false,
            autostart: false,
        },
    );
    app.backend.set_offline(true);
    app.backend.take_sent_requests();
    app.reveal_theme_changes = false;
    app.network_reachable = true;
    app.show_queue_panel = true;
    app.auth = AuthStatus::Connected {
        username: "listener".into(),
    };
    app.user = Some(User {
        id: "listener".into(),
        product: Some("premium".into()),
        ..User::default()
    });
    for (context, songs) in CONTEXTS {
        let id = util::uri_id(context).expect("a context link").to_string();
        if context == ALBUM {
            let page = app.album_pages.entry(id).or_default();
            page.tracks.loaded_once = true;
            page.tracks.next_offset = None;
            page.tracks.total = Some(songs.len() as u32);
            page.tracks.items = songs
                .iter()
                .filter_map(|song| match item(song) {
                    PlayableItem::Track(track) => Some(track),
                    PlayableItem::Episode(_) => None,
                })
                .collect();
        } else {
            let page = app.playlist_pages.entry(id).or_default();
            page.items.loaded_once = true;
            page.items.next_offset = None;
            page.items.total = Some(songs.len() as u32);
            page.items.items = songs
                .iter()
                .map(|song| PlaylistItem {
                    is_local: is_local(song),
                    item: Some(item(song)),
                    ..PlaylistItem::default()
                })
                .collect();
        }
    }
    if mode == Mode::BuiltIn {
        app.local_ready = true;
        app.local_device_id = Some("here".into());
        app.local.connected = true;
    } else {
        app.soloist_onboarding = crate::settings::SoloistOnboarding::Complete;
        app.on_soloist(Update::Status(Status::Ready {
            name: "owned".into(),
            version: "test".into(),
            expires: u64::MAX,
        }));
        app.devices = vec![own_device()];
        if mode == Mode::Soloist {
            app.devices.push(Device {
                is_active: false,
                ..device(PHONE)
            });
        }
        app.bind_soloist_device();
    }
    if mode != Mode::Soloist {
        let files = [LOCAL_ONE, LOCAL_TWO].map(|song| (local_file_key(song), song.into()));
        app.local_files = Some(("music".into(), Arc::new(files.into_iter().collect())));
    }
    app
}

fn own_device() -> Device {
    Device {
        id: Some("own".into()),
        name: "owned".into(),
        is_active: true,
        ..Device::default()
    }
}

fn device(id: &str) -> Device {
    if id == OWN {
        return own_device();
    }
    Device {
        id: Some(id.into()),
        name: id.into(),
        is_active: true,
        ..Device::default()
    }
}

// The session

/// Something the listener does. The numbers are rolled once and fitted to
/// what is on screen, so a step means something wherever it ends up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Wait,
    Next,
    Previous,
    TogglePlay,
    ToggleShuffle,
    ShuffleQueue,
    Repeat(usize),
    Add(usize),
    AddMany(usize),
    PlayNext(usize),
    Insert(usize, usize),
    Remove(usize),
    Move(usize, usize),
    Clear,
    Undo,
    ClickRow(usize),
    Start(usize, usize),
    StartHeader(usize),
    ShufflePlay(usize),
    SongEnds,
    Reopen,
    /// The app opens again while a phone is paused on another song.
    ReopenByPhone,
    /// The player refuses the next skip.
    Refuse,
    /// Playback moves to the phone, or back.
    Switch,
    /// Another app queues a song.
    Elsewhere(usize),
    AddRelinked,
    /// Spotify was asked too much: it takes no additions for a while.
    Limit(usize),
    /// Someone taps Shuffle (even) or Repeat (odd) on a phone: a change made
    /// outside the app, which it has to take on.
    Tap(usize),
    /// The heart beside the playing song.
    Like,
}

#[derive(Clone, Copy, Debug)]
struct Step {
    act: Act,
    /// How long until the next step.
    then: u64,
    /// Decides every delay and shuffle until the next step.
    luck: u64,
}

fn script(seed: u64, undone: bool) -> Vec<Step> {
    let mut dice = Dice::new(seed);
    let steps = 4 + dice.below(26);
    let mut script = vec![Step {
        act: Act::Start(dice.below(64), dice.below(64)),
        then: 800,
        luck: dice.roll(),
    }];
    for _ in 0..steps {
        let (one, two) = (dice.below(64), dice.below(64));
        let act = match dice.below(62) {
            0..=8 => Act::Next,
            9..=12 => Act::Previous,
            13..=15 => Act::TogglePlay,
            16..=17 => Act::ToggleShuffle,
            18..=20 => Act::ShuffleQueue,
            21..=22 => Act::Repeat(one),
            23..=30 => Act::Add(one),
            31..=32 => Act::AddMany(one),
            33..=34 => Act::PlayNext(one),
            35 => Act::Insert(one, two),
            36..=38 => Act::Remove(one),
            39..=41 => Act::Move(one, two),
            42 => Act::Clear,
            43 => Act::Undo,
            44..=47 => Act::ClickRow(one),
            48..=49 => Act::Start(one, two),
            50 => Act::StartHeader(one),
            51 => Act::ShufflePlay(one),
            52..=57 => Act::SongEnds,
            58..=59 => Act::Reopen,
            _ => Act::Wait,
        };
        let then = match dice.below(10) {
            0..=3 => 40 + dice.below(300),
            4..=7 => 300 + dice.below(2_500),
            _ => 3_000 + dice.below(12_000),
        } as u64;
        let luck = dice.roll();
        script.push(Step { act, then, luck });
    }
    if seed.is_multiple_of(3) {
        for _ in 0..1 + dice.below(5) {
            let act = match dice.below(11) {
                0..=2 => Act::Switch,
                3..=4 => Act::Elsewhere(dice.below(64)),
                5 => Act::AddRelinked,
                8 => Act::ReopenByPhone,
                9..=10 => Act::Refuse,
                _ => Act::Limit(dice.below(64)),
            };
            let then = 40 + dice.below(2_500) as u64;
            let luck = dice.roll();
            let at = 1 + dice.below(script.len());
            script.insert(at, Step { act, then, luck });
        }
    }
    if undone && seed % 4 == 1 {
        for _ in 0..1 + dice.below(3) {
            let act = if dice.one_in(2) {
                Act::Like
            } else {
                Act::Tap(dice.below(64))
            };
            let then = 40 + dice.below(4_000) as u64;
            let luck = dice.roll();
            let at = 1 + dice.below(script.len());
            script.insert(at, Step { act, then, luck });
        }
    }
    script
}

enum Due {
    /// A command reaches the built-in player.
    Engine(PlayerCommand),
    /// The built-in player has run a command: librespot takes its time over
    /// each, waiting for Spotify's answer before the next.
    Run(PlayerCommand),
    /// The built-in player is heard playing the song of this load.
    Heard(u64),
    /// A request that changes something reaches Spotify or the mixed queue.
    Change(ApiRequest),
    /// A question is answered, and the answer sets off.
    Ask(ApiRequest),
    Local(Box<LocalState>),
    MixedPlayback(bool),
    SoloistChanged,
    Answer(Box<ApiResponse>),
}

struct Session<'a> {
    mode: Mode,
    root: &'a std::path::Path,
    ctx: &'a egui::Context,
    app: App,
    player: Player,
    dice: Dice,
    now: u64,
    order: u64,
    due: Vec<(u64, u64, Due)>,
    /// When the last command of each lane lands: the player's own commands,
    /// and the Web API's queue writes.
    commands_until: u64,
    /// When the built-in player is through with the commands it was given.
    engine_until: u64,
    writes_until: u64,
    local_until: u64,
    /// What the player would have said, and when.
    past: Vec<(u64, Told, u32)>,
    asked_queue: u64,
    asked_state: u64,
    calm: bool,

    // The built-in player's sound.
    heard: LocalState,
    load: u64,
    loading: Option<u32>,

    /// The built-in player's queue after each change, and when librespot
    /// reports it: a moment later, so a command soon after sees an old one.
    lines: Vec<(u64, QueueLine)>,
    reports: Vec<u64>,
    follower: QueueFollower,
    epoch: Instant,

    /// The songs the listener queued and still waits for, as the screen
    /// should show them.
    wanted: Vec<Song>,
    /// How many of those may leave from the top: songs that started without
    /// the app having shown it yet.
    starting: usize,
    /// Queued songs Previous went back past, which wait again.
    returning: Vec<Song>,
    /// The listener changed the queue in the moment between a song starting
    /// and the app hearing of it, so nobody can say what was meant.
    raced: bool,
    /// Context rows that left from the top.
    gone: Vec<Song>,
    /// The app has yet to learn of something that decides what comes next: a
    /// song that ended, Previous, a start. What Next takes meanwhile is a
    /// guess.
    unsure: bool,
    /// Whether the last Shuffle queue reached the app: with nothing to
    /// shuffle it does nothing, and changes no mode.
    queue_shuffled: bool,
    /// Something was started since the app opened, or opened with it.
    started: bool,
    /// Another song was started over the saved one: the saved songs go when
    /// it plays, unless it turns out to be the same song.
    saved_may_go: bool,
    /// How many songs were in the saved queue when the app opened.
    saved: usize,
    /// The mixed queue gave way to an ordinary playlist, whose queue refuses
    /// local files.
    files_may_go: bool,
    /// A mixed queue gave way to a plain one. What was queued since the play
    /// is there already, so the older songs line up behind it.
    old_go_last: bool,
    /// Previous was pressed since the list last settled.
    gone_back: bool,
    /// A queued copy of the playing song may have been taken for the song of
    /// the playlist, or the other way round: no answer marks queued rows. The
    /// rows stay right, the line below Playing next may be a copy off.
    split_unclear: bool,
    /// The listener started something else before a clicked row could start.
    /// Nobody tells the app that its song still waits, so it may be listed
    /// with the playlist's.
    unclaimed: bool,
    was_loaded: bool,
    added_at: HashMap<Song, u64>,
    /// When the player last listed each song below the queued ones, where a
    /// song that repeats on its own ends up.
    listed_below: HashMap<Song, u64>,
    /// Until when Spotify takes no additions.
    limited_until: u64,
    /// When Next or Pause was pressed, until the app has sent it.
    pressed: Vec<(u64, RemoteAction)>,
    /// Songs Next took off the list whose additions had not left yet.
    taken: Vec<Song>,
    /// What each Next took off the list, until the player has made it.
    popped: Vec<Option<Song>>,
    /// The queued songs the last click on a queue row took off the list.
    clicked: Vec<Song>,
    /// How many skips the player still refuses.
    refusals: usize,
    /// A skip was refused or replaced. Until every answer is in, the app can
    /// only guess which of the skips before and after it were made, so just
    /// where the list settles is checked.
    skip_failed: bool,
    /// Saved songs that wait for this computer while the phone is chosen.
    aside: Vec<Song>,
    /// Rows that play as a list of their own, songs queued earlier included.
    plain_rows: Vec<Song>,
    /// What the app sent that it should not have.
    fault: Option<String>,
    log: Option<Vec<String>>,

    // What the listener did must never be undone by itself.
    /// What the screen showed before and after one of the listener's
    /// choices: it must not show the first again until another choice.
    held: Vec<(&'static str, String, String)>,
    /// Shuffle and Repeat as the listener left them.
    pinned: (Option<bool>, Option<RepeatMode>),
    /// What a tap on the phone set, until the app shows it.
    tapped: (Option<bool>, Option<RepeatMode>),
    /// When the last play reached the player, and the moment before it.
    /// Spotify's answers lag behind it for a while.
    landed: Option<(u64, u64)>,
    /// When the player's Shuffle changed, and what it was before. Spotify
    /// remembers the account's Shuffle late, and restores it on a play.
    shuffle_was: Vec<(u64, bool)>,
    /// Liked Songs, as Spotify holds them.
    liked: Vec<Song>,
    liked_song: Option<Song>,
    /// Every play is answered late and with the Shuffle Spotify remembers.
    always_stale: bool,
    /// Whether answers lag behind plays, Spotify restores the Shuffle it
    /// remembers, a phone taps Shuffle and Repeat, the heart is used, and
    /// whether nothing the listener did may be undone by itself.
    undone: bool,
}

type Outcome = Result<(), String>;

impl<'a> Session<'a> {
    fn new(mode: Mode, root: &'a std::path::Path, ctx: &'a egui::Context) -> Self {
        let app = open(mode, root);
        let heard = app.local.clone();
        Self {
            mode,
            root,
            ctx,
            app,
            player: Player::new(mode),
            dice: Dice::new(1),
            now: 0,
            order: 0,
            due: Vec::new(),
            commands_until: 0,
            engine_until: 0,
            writes_until: 0,
            local_until: 0,
            past: vec![(0, Told::default(), 0)],
            asked_queue: 0,
            asked_state: 0,
            calm: false,
            heard,
            load: 0,
            loading: None,
            lines: vec![(0, QueueLine::default())],
            reports: Vec::new(),
            follower: QueueFollower::default(),
            epoch: Instant::now(),
            wanted: Vec::new(),
            starting: 0,
            returning: Vec::new(),
            raced: false,
            gone: Vec::new(),
            unsure: false,
            queue_shuffled: false,
            started: false,
            saved_may_go: false,
            saved: 0,
            files_may_go: false,
            old_go_last: false,
            gone_back: false,
            split_unclear: false,
            unclaimed: false,
            was_loaded: false,
            added_at: HashMap::new(),
            listed_below: HashMap::new(),
            limited_until: 0,
            pressed: Vec::new(),
            taken: Vec::new(),
            popped: Vec::new(),
            clicked: Vec::new(),
            refusals: 0,
            skip_failed: false,
            aside: Vec::new(),
            plain_rows: Vec::new(),
            fault: None,
            log: None,
            held: Vec::new(),
            pinned: (None, None),
            tapped: (None, None),
            landed: None,
            shuffle_was: Vec::new(),
            liked: Vec::new(),
            liked_song: None,
            always_stale: false,
            undone: undone(),
        }
    }

    fn note(&mut self, line: impl FnOnce(&Self) -> String) {
        if self.log.is_none() {
            return;
        }
        let line = format!("{:>6} {}", self.now, line(self));
        if let Some(log) = &mut self.log {
            // Most moments change nothing on screen.
            let same = |before: &String| before.get(6..) == line.get(6..);
            if !log.iter().rev().take(3).any(same) {
                log.push(line);
            }
        }
    }

    fn later(&mut self, at: u64, due: Due) {
        self.order += 1;
        self.due.push((at, self.order, due));
    }

    fn delay(&mut self) -> u64 {
        if self.calm {
            10 + self.dice.below(60) as u64
        } else {
            self.dice.delay()
        }
    }

    // What the screen shows

    fn shown(&self) -> Option<Vec<Song>> {
        let queue = self.app.queue.get()?;
        Some(queue.queue.iter().map(|row| known(row.uri())).collect())
    }

    fn playing_shown(&self) -> Option<Song> {
        self.app.current_track_uri().as_deref().map(known)
    }

    /// The frame on screen must be one the listener's own actions and the
    /// songs that started explain.
    fn look(&mut self) -> Outcome {
        if let Some(fault) = self.fault.take() {
            return Err(fault);
        }
        self.never_undone()?;
        if let Some((at, action)) = self.pressed.first()
            && self.now - at > PRESS_WAITS
        {
            let waited = self.now - at;
            return Err(format!(
                "{action:?} was pressed {waited} ms ago and never sent"
            ));
        }
        let Some(rows) = self.shown() else {
            if self.was_loaded {
                return Err("the whole list vanished".into());
            }
            return Ok(());
        };
        self.was_loaded = true;
        let (hand, rest) = rows.split_at(self.app.queued_rows_len());
        let hand = &mine(hand)[..];
        if self.saved_may_go
            && self.app.resume_queue.is_empty()
            && let Some(saved) =
                (1..=self.saved.min(self.wanted.len())).find(|saved| self.wanted[*saved..] == *hand)
        {
            self.wanted.drain(..saved);
            self.saved_may_go = false;
        }
        // A queued copy of the playing song may start without a trace: no
        // answer tells it from the copy before it. The list has to come
        // right by itself, which `compare` checks.
        let told = self.player.told();
        self.raced |= told.current.is_some() && told.hand().first() == told.current.as_ref();
        // The same while the queued one is still on its way.
        self.raced |= self.adding()
            && told.current.is_some_and(|song| {
                self.wanted.first() == Some(&song) || self.returning.contains(&song)
            });
        if self.files_may_go {
            let files = |songs: &[Song]| songs.iter().filter(|song| is_local(song)).count();
            let others = |songs: &[Song]| -> Vec<Song> {
                let songs = songs.iter().copied();
                songs.filter(|song| !is_local(song)).collect()
            };
            if files(hand) == 0 {
                self.wanted.retain(|song| !is_local(song));
            } else if files(hand) < files(&self.wanted) && others(hand) == others(&self.wanted) {
                // Refused one at a time.
                self.wanted = hand.to_vec();
            }
        }
        if self.skip_failed {
            self.wanted = hand.to_vec();
        }
        let explained = self.explain(hand);
        if !self.raced && !self.unclaimed && !self.split_unclear {
            explained?;
            let doubled = |song: &&Song| {
                !self.app.queue_remembered
                    && hand.contains(song)
                    && !self.plain_rows.contains(song)
                    && CONTEXTS.iter().all(|(_, songs)| !songs.contains(song))
            };
            if let Some(song) = rest.iter().find(doubled)
                // Every answer from then has come by now.
                && self.listed_below.get(song).is_none_or(|at| self.now - at > 15_000)
                && !told.rows.iter().any(|(row, hand)| row == song && !hand)
            {
                return Err(format!("{} is listed twice", short(song)));
            }
        }
        let mut due = self.due.iter();
        if self.unsure
            && !due.any(|(_, _, due)| matches!(due, Due::Change(_) | Due::Engine(_) | Due::Run(_)))
        {
            let told = self.player.told();
            self.unsure = self.playing_shown() != told.current || rows != told.listed();
        }
        if !self.unsure {
            // With nothing on its way, the player itself lists it again, in
            // another round of the playlist.
            let listed = self.player.told().listed();
            self.gone.retain(|song| !listed.contains(song));
        }
        if let Some(back) = rest.iter().find(|song| self.gone.contains(song)) {
            return Err(format!("{} left and came back to Next up", short(back)));
        }
        if self.app.resume_queue.is_empty() && !self.saved_may_go {
            self.saved = 0;
        }
        Ok(())
    }

    /// What the listener chose last, as the screen shows it now.
    fn facts(&self) -> [(&'static str, String); 3] {
        let liked = self.liked_song.and_then(|song| self.app.is_saved(song));
        [
            (
                "playing song",
                format!("{:?}", self.playing_shown().map(short)),
            ),
            ("context", format!("{:?}", self.app.playing_context_uri())),
            ("heart", format!("{liked:?}")),
        ]
    }

    /// Notes what a choice changed on screen, which nothing but another
    /// choice may change back.
    fn hold(&mut self, act: Act, before: [(&'static str, String); 3]) {
        if !self.undone {
            return;
        }
        let starts = matches!(
            act,
            Act::Start(..) | Act::StartHeader(_) | Act::ShufflePlay(_)
        );
        // Neither changes what plays.
        let beside = matches!(
            act,
            Act::Wait
                | Act::Add(_)
                | Act::AddMany(_)
                | Act::PlayNext(_)
                | Act::Insert(..)
                | Act::Remove(_)
                | Act::Move(..)
                | Act::Clear
                | Act::Undo
                | Act::ToggleShuffle
                | Act::ShuffleQueue
                | Act::Repeat(_)
                | Act::Limit(_)
                | Act::Elsewhere(_)
                | Act::AddRelinked
                | Act::Like
                | Act::Tap(_)
                | Act::Refuse
        );
        for ((what, from), (_, to)) in before.into_iter().zip(self.facts()) {
            let (owns, touches) = match what {
                "heart" => (
                    act == Act::Like,
                    matches!(act, Act::Like | Act::Reopen | Act::ReopenByPhone),
                ),
                _ => (starts, !beside),
            };
            if touches {
                self.held.retain(|(held, _, _)| *held != what);
            }
            if owns && from != to {
                self.held.push((what, from, to));
            }
        }
        // Spotify takes Repeat a song off on a skip by itself.
        let shuffles = matches!(
            act,
            Act::ToggleShuffle | Act::ShufflePlay(_) | Act::Reopen | Act::ReopenByPhone
        ) || (act == Act::ShuffleQueue && self.queue_shuffled);
        let repeats = matches!(
            act,
            Act::Repeat(_)
                | Act::Next
                | Act::Previous
                | Act::ClickRow(_)
                | Act::SongEnds
                | Act::Reopen
                | Act::ReopenByPhone
                | Act::Switch
        );
        if shuffles {
            self.tapped.0 = None;
        }
        if matches!(act, Act::Repeat(_) | Act::Reopen | Act::ReopenByPhone) {
            self.tapped.1 = None;
        }
        let started = self.started;
        self.pinned.0 = (started && self.tapped.0.is_none()).then_some(self.app.shuffle_wanted);
        self.pinned.1 =
            (started && self.tapped.1.is_none() && !repeats).then_some(self.app.repeat_wanted);
    }

    /// Nothing the listener did flickers away and comes back.
    fn never_undone(&mut self) -> Outcome {
        if !self.undone {
            return Ok(());
        }
        let now = self.facts();
        for (what, from, to) in &self.held {
            let shown = &now.iter().find(|(fact, _)| fact == what).expect("a fact").1;
            if shown == from {
                return Err(format!(
                    "the {what} went back from {to} to {from} by itself"
                ));
            }
        }
        let (shuffle, repeat) = (self.app.shuffle_wanted, self.app.repeat_wanted);
        if self.tapped.0 == Some(shuffle) {
            (self.tapped.0, self.pinned.0) = (None, Some(shuffle));
        }
        if self.tapped.1 == Some(repeat) {
            (self.tapped.1, self.pinned.1) = (None, Some(repeat));
        }
        if self.pinned.0.is_some_and(|pinned| pinned != shuffle) {
            return Err(format!("Shuffle turned {} by itself", on_off(shuffle)));
        }
        if self.pinned.1.is_some_and(|pinned| pinned != repeat) {
            return Err(format!("Repeat turned to {repeat:?} by itself"));
        }
        Ok(())
    }

    fn explain(&mut self, hand: &[Song]) -> Outcome {
        let most = self.starting.min(self.wanted.len());
        for started in 0..=most {
            if self.wanted[started..] == *hand {
                self.wanted.drain(..started);
                self.starting -= started;
                return Ok(());
            }
        }
        let some = 1..=self.returning.len();
        for (passed, count) in some
            .clone()
            .flat_map(|count| (0..count).map(move |passed| (passed, count)))
        {
            // The first of them may have started since.
            let back = self.returning.iter().rev().take(count).skip(passed);
            for started in 0..=most {
                if back.clone().chain(&self.wanted[started..]).eq(hand) {
                    self.returning.clear();
                    self.wanted = hand.to_vec();
                    self.starting -= started;
                    return Ok(());
                }
            }
        }
        for from in 0..self.aside.len() {
            for started in 0..=most {
                let mine = self.wanted[started..].iter();
                if mine.chain(&self.aside[from..]).eq(hand) {
                    // Music on the phone drops them.
                    self.saved = self.aside.len() - from;
                    self.saved_may_go |= self.player.device == PHONE && self.player.playing;
                    self.aside.clear();
                    self.wanted = hand.to_vec();
                    self.starting -= started;
                    return Ok(());
                }
            }
        }
        if self.old_go_last {
            for started in 0..=most {
                let (mut mine, mut theirs) = (self.wanted[started..].to_vec(), hand.to_vec());
                let playing = self.playing_shown();
                if started == 1 && mine.iter().any(|song| Some(*song) == playing) {
                    // One of the newer songs has started.
                    mine = self.wanted.clone();
                    let at = mine.iter().position(|song| Some(*song) == playing);
                    mine.remove(at.expect("found above"));
                }
                mine.sort_unstable();
                theirs.sort_unstable();
                if mine == theirs {
                    self.wanted = hand.to_vec();
                    self.starting -= started;
                    return Ok(());
                }
            }
        }
        Err(format!(
            "Playing next shows {}, not {} (up to {most} may have started)",
            shorts(hand),
            shorts(&self.wanted),
        ))
    }

    // Time

    fn pass(&mut self, until: u64) -> Outcome {
        loop {
            let next = self
                .due
                .iter()
                .enumerate()
                .min_by_key(|(_, (at, order, _))| (*at, *order))
                .map(|(index, (at, _, _))| (index, *at));
            let frame = if self.calm { 700 } else { 250 };
            let to = next
                .map_or(until, |(_, at)| at.min(until))
                .min(self.now + frame)
                .max(self.now);
            if to > self.now {
                crate::clock::advance(Duration::from_millis(to - self.now));
                self.now = to;
            }
            if let Some((index, at)) = next
                && at <= self.now
            {
                let (_, _, due) = self.due.remove(index);
                self.happen(due);
            }
            self.app.tick(self.ctx);
            self.collect();
            self.look()?;
            if self.now >= until && self.due.iter().all(|(at, _, _)| *at > self.now) {
                return Ok(());
            }
        }
    }

    /// Takes what the app sent and puts it on its way.
    fn collect(&mut self) {
        while !self.app.actions.is_empty() {
            for action in std::mem::take(&mut self.app.actions) {
                self.app.apply(action, self.ctx);
            }
        }
        for command in self.app.backend.take_player_commands() {
            let at = (self.now + 1 + self.dice.below(20) as u64).max(self.commands_until);
            self.commands_until = at;
            match command {
                PlayerCommand::Next => self.sent(RemoteAction::Next),
                PlayerCommand::Toggle => self.sent(RemoteAction::Pause),
                _ => {}
            }
            self.later(at, Due::Engine(command));
        }
        for request in self.app.backend.take_sent_requests() {
            let skips = matches!(
                &request,
                ApiRequest::QueueJump { .. }
                    | ApiRequest::Remote {
                        action: RemoteAction::Next,
                        ..
                    }
            );
            if skips && !self.app.pending_queue_batches.is_empty() {
                // Sent after two seconds, ahead of the answer to an addition.
                // Nobody can tell yet which of the two the player gets first.
                self.skip_failed = true;
                self.unsure = true;
                self.gone.clear();
            }
            if let ApiRequest::Remote {
                action, device_id, ..
            } = &request
            {
                let starts = matches!(
                    action,
                    RemoteAction::Play
                        | RemoteAction::Pause
                        | RemoteAction::Next
                        | RemoteAction::Previous
                );
                if starts && self.app.target() != Target::Remote(device_id.clone()) {
                    let now = self.app.target();
                    self.fault = Some(format!("{action:?} went to {device_id:?}, not {now:?}"));
                }
                self.sent(*action);
            }
            if matches!(request, ApiRequest::QueueJump { .. }) {
                self.sent(RemoteAction::Play);
            }
            match &request {
                ApiRequest::PlaybackState { .. } | ApiRequest::Queue { .. } => {
                    let mut at = self.now + self.delay() / 2;
                    if self.mode == Mode::Mixed {
                        // One lock holds the mixed queue, taken in turn.
                        at = at.max(self.commands_until);
                    }
                    self.later(at, Due::Ask(request));
                }
                ApiRequest::AddToQueue { .. } | ApiRequest::AddManyToQueue { .. } => {
                    // Assumed: an add never lands before a command given
                    // earlier. The other way round happens.
                    let at = (self.now + self.delay()).max(self.commands_until);
                    let at = if self.player.mixed.is_some() {
                        at
                    } else {
                        at.max(self.limited_until)
                    };
                    let limited = self.player.mixed.is_none() && self.limited_until > self.now;
                    let lane = if self.mode == Mode::Mixed && !limited {
                        &mut self.commands_until
                    } else {
                        &mut self.writes_until
                    };
                    *lane = at.max(*lane);
                    let at = *lane;
                    self.later(at, Due::Change(request));
                }
                ApiRequest::Remote { .. }
                | ApiRequest::ShufflePlay { .. }
                | ApiRequest::Reshuffle { .. }
                | ApiRequest::MixedOrder { .. }
                | ApiRequest::QueueJump { .. }
                | ApiRequest::Transfer { .. }
                | ApiRequest::RemoveFromQueue { .. }
                | ApiRequest::MoveInQueue { .. } => {
                    if replaces(&request) {
                        self.supersede();
                    }
                    let at = (self.now + self.delay()).max(self.commands_until);
                    self.commands_until = at;
                    self.later(at, Due::Change(request));
                }
                ApiRequest::Contains { .. } if self.undone => {
                    let at = self.now + self.delay() / 2;
                    self.later(at, Due::Ask(request));
                }
                // Its own lane: Liked Songs are not the player.
                ApiRequest::SetSaved { .. } if self.undone => {
                    let at = self.now + self.delay();
                    self.later(at, Due::Change(request));
                }
                // Covers, names: nothing the queue waits for.
                _ => {}
            }
        }
    }

    fn sent(&mut self, action: RemoteAction) {
        if let Some(at) = self.pressed.iter().position(|(_, held)| *held == action) {
            self.pressed.remove(at);
        }
        if action == RemoteAction::Play && self.adding() {
            // A click went ahead of songs it passes over, after two seconds.
            // They still come, and the app tries to tell them from the
            // playlist's.
            self.unclaimed = true;
        }
        if action == RemoteAction::Next && !self.taken.is_empty() {
            // Its song had two seconds to arrive. It still waits.
            let taken = std::mem::take(&mut self.taken);
            if self.adding() {
                self.returning.splice(0..0, taken.into_iter().rev());
                self.unsure = true;
                self.gone.clear();
            }
        }
    }

    fn adding(&self) -> bool {
        let mut due = self.due.iter();
        due.any(|(_, _, due)| matches!(due, Due::Change(ApiRequest::AddManyToQueue { .. })))
    }

    /// A song queued on the phone brings up the phone's list. Those saved here
    /// wait for this computer, and come back with it unless others play.
    fn set_aside(&mut self) {
        let phone = self.app.target() == Target::Remote(Some(PHONE.into()));
        if phone && !self.app.resume_queue.is_empty() && self.app.manual_queue.is_empty() {
            self.aside = std::mem::take(&mut self.wanted);
            self.saved = 0;
        }
    }

    /// Another choice drops the presses that still wait.
    fn never_sent(&mut self) {
        self.pressed.clear();
        let mut held = self.app.skips_after_adds.iter();
        let skips = held.clone().filter(|held| {
            matches!(&held.request, ApiRequest::Remote { action, .. } if *action == RemoteAction::Next)
        });
        let left = self.popped.len().saturating_sub(skips.count());
        self.popped.truncate(left);
        if held.any(|held| matches!(held.request, ApiRequest::QueueJump { .. })) {
            self.click_failed();
        }
        let taken = std::mem::take(&mut self.taken);
        self.returning.splice(0..0, taken.into_iter().rev());
    }

    /// A click on a queue row never came to anything, so the songs it took
    /// off the list still wait.
    fn click_failed(&mut self) {
        let clicked = std::mem::take(&mut self.clicked);
        self.returning.splice(0..0, clicked.into_iter().rev());
        self.skip_failed = true;
        self.unsure = true;
        self.gone.clear();
    }

    /// Whether the player refuses this skip. The last song the skips took
    /// off the list then waits again.
    fn refuses(&mut self, request: &ApiRequest) -> bool {
        let jump = matches!(request, ApiRequest::QueueJump { .. });
        let next =
            matches!(request, ApiRequest::Remote { action, .. } if *action == RemoteAction::Next);
        if !jump && !next {
            return false;
        }
        let refused = self.refusals > 0;
        if refused {
            self.refusals -= 1;
            self.skip_failed = true;
            self.unsure = true;
            self.gone.clear();
            if jump {
                self.click_failed();
            } else if let Some(song) = self.popped.pop().flatten() {
                self.returning.push(song);
            }
        } else if next && !self.popped.is_empty() {
            self.popped.remove(0);
        }
        refused
    }

    /// A phone paused on a song of its own, days ago. It does nothing, so the
    /// saved songs are still there.
    fn phone_paused(&mut self) -> Outcome {
        if self.mode == Mode::Soloist {
            self.player.device = PHONE;
            self.remember();
            return self.settle();
        }
        let saved = self.app.resume_queue.clone();
        let mut state = PlaybackState {
            device: Some(device(PHONE)),
            item: Some(item(GUESTS[0])),
            ..PlaybackState::default()
        };
        state.progress_ms = Some(60_000);
        for state in [Some(state), None] {
            self.app.handle_api(ApiResponse::PlaybackState {
                seq: self.app.remote_poll_seq,
                result: Ok(state),
            });
            self.app.on_now_playing_changed();
            if self.app.resume_queue != saved {
                return Err("a paused phone took the saved songs".into());
            }
        }
        Ok(())
    }

    /// Whether another app's song waits among ours while the app has no list
    /// from before to compare the next one with. Only that tells such a song
    /// from the playlist's, so it may take ours for the playlist's, too.
    fn guest_unclear(&self, act: Act) -> bool {
        let told = self.player.told();
        let guests = told.rows.iter().any(|(song, _)| GUESTS.contains(song));
        if !guests && !matches!(act, Act::Elsewhere(_)) {
            return false;
        }
        match act {
            Act::Wait
            | Act::TogglePlay
            | Act::Switch
            | Act::Reopen
            | Act::ReopenByPhone
            | Act::Refuse
            | Act::Limit(_)
            | Act::Tap(_)
            | Act::Like => false,
            Act::Add(_) | Act::AddMany(_) | Act::AddRelinked | Act::Elsewhere(_) => {
                self.shown().is_none_or(|rows| rows != told.listed())
            }
            Act::Start(..) | Act::StartHeader(_) | Act::ShufflePlay(_) => !self.wanted.is_empty(),
            _ => !self.app.pending_queue_adds.is_empty(),
        }
    }

    /// Whether another app's song plays before the one on top of the list.
    fn guest_ahead(&self, rows: &[Song]) -> bool {
        let told = self.player.told().listed();
        told.first() != rows.first() && told.first().is_some_and(|song| GUESTS.contains(song))
    }

    /// A newer choice drops the plays still on their way.
    fn supersede(&mut self) {
        let mut dropped = Vec::new();
        self.due.retain(|(_, _, due)| match due {
            Due::Change(request) if replaces(request) => {
                dropped.push(match request {
                    ApiRequest::QueueJump { uri, .. } => Some(uri.clone()),
                    _ => None,
                });
                false
            }
            _ => true,
        });
        if dropped.iter().any(Option::is_some) {
            self.click_failed();
        }
        for jump in dropped {
            let at = self.now + self.delay();
            self.later(
                at,
                Due::Answer(Box::new(ApiResponse::StartSuperseded { jump })),
            );
        }
    }

    fn happen(&mut self, due: Due) {
        match due {
            Due::Engine(command) => {
                self.note(|_| format!("  player: {}", brief(&command)));
                let reported = self.reported();
                let position = self.player.position(self.now);
                let now = self.epoch + Duration::from_millis(self.now);
                for command in self.follower.send(command, reported, position, now) {
                    let at =
                        self.engine_until.max(self.now) + ENGINE_MS + self.dice.below(80) as u64;
                    self.engine_until = at;
                    self.later(at, Due::Run(command));
                }
            }
            Due::Run(command) => {
                let repeat_one = self.player.spotify.repeat_track;
                let chosen = matches!(command, PlayerCommand::Repeat(_));
                self.engine(command);
                if repeat_one && !chosen {
                    self.repeat_one_ended();
                }
                self.remember();
            }
            Due::Heard(load) if load == self.load => {
                let Some(position) = self.loading.take() else {
                    return;
                };
                self.player.at(position, self.now);
                let song = self.player.told().current.expect("a song loads");
                self.heard.track = Some(LocalTrack {
                    uri: song.into(),
                    title: short(song).into(),
                    duration_ms: LENGTH_MS,
                    ..LocalTrack::default()
                });
                self.heard.track_sequence += 1;
                // librespot's state says where the song came from.
                let current = self.player.spotify.current;
                self.heard.from_queue = Some(current.is_some_and(|slot| slot.from == From::Hand));
                self.heard.loading = false;
                self.heard.loading_uri = None;
                self.say_local();
            }
            Due::Heard(_) => {}
            Due::Change(request) => {
                self.note(|_| format!("  asked: {}", brief(&request)));
                self.change(request);
                self.remember();
            }
            Due::Ask(request) => self.ask(request),
            Due::Local(mut state) => {
                state.position_at = state.position_at.map(|_| Instant::now());
                self.note(|_| {
                    format!(
                        "  local: {} {:?}, loading {:?}",
                        state.track.as_ref().map_or("-", |track| short(&track.uri)),
                        state.playback,
                        state.loading_uri.as_deref().map(short)
                    )
                });
                self.app.handle_local(*state);
            }
            Due::MixedPlayback(active) => {
                self.note(|_| format!("  mixed: {active}"));
                self.app.on_mixed_playback(active);
            }
            Due::SoloistChanged => self
                .app
                .on_soloist(crate::soloist::Update::Changed { queue: true }),
            Due::Answer(response) => {
                self.note(|_| format!("  answer: {}", answer(&response)));
                self.app.handle_api(*response);
            }
        }
        self.note(|session| format!("         app: {}", session.screen()));
    }

    fn screen(&self) -> String {
        let current = self.app.current_track_uri();
        let current = current.as_deref().map_or("-", short);
        match self.shown() {
            Some(rows) => {
                let (hand, rest) = rows.split_at(self.app.queued_rows_len());
                format!(
                    "{current} | {} {}; holds {}, {} of them saved",
                    shorts(hand),
                    shorts(rest),
                    shorts(self.app.queued_by_hand()),
                    self.app.resume_queue.len()
                )
            }
            None => format!("{current} | no list"),
        }
    }

    fn remember(&mut self) {
        let told = self.player.told();
        self.note(|_| {
            let rows: Vec<Song> = told.rows.iter().map(|(song, _)| *song).collect();
            let (hand, rest) = rows.split_at(told.queued());
            format!(
                "         truth: {} | {} {}",
                told.current.map_or("-", short),
                shorts(hand),
                shorts(&rest[..rest.len().min(LISTED)])
            )
        });
        let position = self.player.position(self.now);
        let below = told.rows.iter().filter(|(_, hand)| !hand);
        let at = self.now;
        self.listed_below.extend(below.map(|(song, _)| (*song, at)));
        // What plays on another device replaces the songs saved here.
        self.saved_may_go |= self.saved > 0 && self.player.device == PHONE && self.player.playing;
        if self.mode == Mode::BuiltIn {
            let line = self.player.spotify.line();
            if self.lines.last().is_none_or(|(_, last)| *last != line) {
                self.lines.push((self.now, line));
                self.reports.push(self.now + 5 + self.now * 7 % 60);
            }
        }
        let was = self.past.last().map(|(_, before, _)| before.shuffle);
        if self.started && was.is_some_and(|was| was != told.shuffle) {
            self.shuffle_was.push((self.now, !told.shuffle));
        }
        self.past.push((self.now, told, position));
        if self.past.len() > 64 {
            self.past.remove(0);
        }
    }

    // The model's side

    /// The queue as librespot last reported it.
    fn reported(&mut self) -> QueueLine {
        let now = self.now;
        let reported = self.reports.iter().filter(|at| **at <= now).max();
        if let Some(reported) = reported.copied() {
            self.reports.retain(|at| *at > now);
            let known = self.lines.iter().rposition(|(at, _)| *at <= reported);
            self.lines.drain(..known.unwrap_or(0));
        }
        self.lines[0].1.clone()
    }

    /// What was true at `at`.
    fn recall(&self, at: u64) -> (Told, u32) {
        let mut past = self.past.iter().rev();
        let found = past.find(|(when, _, _)| *when <= at);
        let (_, told, position) = found.unwrap_or(&self.past[0]);
        (told.clone(), *position)
    }

    /// The Shuffle Spotify remembers for the account: the one from before
    /// the last change, until it catches up.
    fn remembered(&self) -> bool {
        match self.shuffle_was.last() {
            Some((at, was)) if self.now - at < REMEMBERED_AFTER => *was,
            _ => self.player.told().shuffle,
        }
    }

    fn ask(&mut self, request: ApiRequest) {
        let lag = if self.calm || self.player.mixed.is_some() || !self.dice.one_in(4) {
            0
        } else {
            self.dice.below(1_200) as u64
        };
        let seen = self.now.saturating_sub(lag);
        let lost = !self.calm && self.dice.one_in(12);
        let twice = self.dice.one_in(15);
        let failed = || ApiError::Network("the answer was lost".into());
        let mut late = 0;
        let responses: Vec<ApiResponse> = match request {
            ApiRequest::Queue { seq } => {
                // Spotify never takes back what it has said already.
                self.asked_queue = self.asked_queue.max(seen);
                let (told, _) = self.recall(self.asked_queue);
                let queue = Queue {
                    currently_playing: told.current.map(answered),
                    queue: told.listed().into_iter().map(answered).collect(),
                };
                let result = || {
                    if lost {
                        Err(failed())
                    } else {
                        Ok(queue.clone())
                    }
                };
                let mixed = self.player.mixed.is_some();
                let answer = || match result() {
                    // The mixed queue is Spotifast's own and marks its rows.
                    Ok(queue) if mixed => ApiResponse::MixedQueue {
                        seq,
                        by_hand: told.hand().len(),
                        queue,
                        line: self.player.mixed.as_ref().map(|mixed| MixedLine {
                            ticket: mixed.ticket,
                            line: mixed.line.line(),
                            songs: std::sync::Arc::clone(&mixed.songs),
                            previous: mixed
                                .line
                                .previous_item()
                                .map(|row| Box::new(answered(row.song))),
                        }),
                    },
                    result => ApiResponse::Queue { seq, result },
                };
                std::iter::repeat_with(answer).take(2).collect()
            }
            ApiRequest::Contains { uris } => {
                let result = if lost {
                    Err(failed())
                } else {
                    Ok(uris
                        .iter()
                        .map(|uri| self.liked.contains(&known(uri)))
                        .collect())
                };
                let answer = || ApiResponse::Contains {
                    uris: uris.clone(),
                    result: result.clone(),
                };
                std::iter::repeat_with(answer).take(2).collect()
            }
            ApiRequest::PlaybackState { seq } => {
                // Just after a play Spotify may still tell of the moment
                // before it, and of the Shuffle it remembers for the account,
                // until it has told of the play once.
                let landed = self
                    .landed
                    .filter(|(at, _)| self.now - at < STALE_FOR && *at > self.asked_state);
                let stale = landed.filter(|_| self.always_stale || self.dice.one_in(3));
                let remembered = landed
                    .filter(|_| self.player.mixed.is_none())
                    .filter(|_| self.always_stale || self.dice.one_in(3))
                    .map(|_| self.remembered());
                let (mut told, then) = match stale {
                    Some((_, before)) => {
                        late = self.dice.below(1_500) as u64;
                        self.recall(before)
                    }
                    None => {
                        self.asked_state = self.asked_state.max(seen);
                        self.recall(self.asked_state)
                    }
                };
                if let Some(remembered) = remembered {
                    told.shuffle = remembered;
                }
                let position = if lag == 0 && stale.is_none() {
                    self.player.position(self.now)
                } else {
                    then
                };
                let device = if self.mode == Mode::BuiltIn {
                    Device {
                        id: Some("here".into()),
                        ..Device::default()
                    }
                } else {
                    device(self.player.device)
                };
                let state = told.current.map(|song| PlaybackState {
                    device: Some(device),
                    repeat_state: told.repeat.api_name().into(),
                    shuffle_state: told.shuffle,
                    context: told.context.map(|uri| Context {
                        uri: uri.into(),
                        kind: "playlist".into(),
                    }),
                    progress_ms: Some(position),
                    is_playing: told.playing,
                    item: Some(answered(song)),
                    ..PlaybackState::default()
                });
                let result = || {
                    if lost {
                        Err(failed())
                    } else {
                        Ok(state.clone())
                    }
                };
                let answer = || ApiResponse::PlaybackState {
                    seq,
                    result: result(),
                };
                std::iter::repeat_with(answer).take(2).collect()
            }
            _ => unreachable!("only questions are asked"),
        };
        // Now and then the same answer comes twice.
        for response in responses.into_iter().take(1 + usize::from(twice)) {
            let at = self.now + self.delay() + late;
            self.later(at, Due::Answer(Box::new(response)));
        }
    }

    fn engine(&mut self, command: PlayerCommand) {
        let now = self.now;
        match command {
            PlayerCommand::Toggle => {
                if self.player.spotify.current.is_none() || self.heard.playback == Playback::Stopped
                {
                    return;
                }
                let position = self.player.position(now);
                self.player.at(position, now);
                self.player.playing = !self.player.playing;
                if self.loading.is_none() {
                    self.say_local();
                }
            }
            PlayerCommand::Next => {
                if self.player.spotify.advance() {
                    self.load_song(0);
                } else {
                    self.stop();
                }
            }
            PlayerCommand::Previous => {
                if self.player.spotify.current.is_none() {
                    return;
                }
                if self.player.position(now) >= 3_000 {
                    self.player.at(0, now);
                    self.say_local();
                } else if self.player.spotify.back() {
                    self.load_song(0);
                } else {
                    self.player.spotify.settle_at(0);
                    if self.player.spotify.repeat_context {
                        self.load_song(0);
                    } else {
                        self.stop();
                    }
                }
            }
            PlayerCommand::ClearQueue => self.player.spotify.clear_queued(),
            PlayerCommand::AddToQueue(uri) => self.player.spotify.queue(known(&uri)),
            PlayerCommand::RemoveNextTrack { index, uri } => {
                self.player.spotify.remove(index, known(&uri));
            }
            PlayerCommand::Seek(position) => {
                if self.player.spotify.current.is_none() {
                    return;
                }
                self.player.at(position, now);
                self.say_local();
            }
            PlayerCommand::Shuffle(on) => {
                self.player.spotify.set_shuffle(on, &mut self.dice);
                self.say_local();
            }
            PlayerCommand::Repeat(mode) => {
                self.player.spotify.set_repeat(mode);
                self.say_local();
            }
            PlayerCommand::Load(spec) => {
                self.landed = self.undone.then_some((now, now.saturating_sub(1)));
                let (context, songs) = match &spec.context_uri {
                    Some(uri) if uri.starts_with("spotify:track:") => {
                        (Some(known(uri)), vec![known(uri)])
                    }
                    Some(uri) => {
                        let songs = songs_of(uri).iter().copied();
                        (
                            Some(known(uri)),
                            songs.filter(|song| !is_local(song)).collect(),
                        )
                    }
                    None => (None, spec.uris.iter().map(|uri| known(uri)).collect()),
                };
                let start = match &spec.offset_uri {
                    Some(uri) => Some(songs.iter().position(|song| song == uri).unwrap_or(0)),
                    None => spec.offset_index.map(|at| at as usize),
                };
                let repeat = spec.repeat.unwrap_or(self.heard.repeat);
                let modes = (spec.shuffle.unwrap_or(false), repeat);
                self.player
                    .spotify
                    .load(context, songs, start, modes, &mut self.dice);
                self.player.playing = spec.play;
                self.load_song(spec.position_ms);
            }
            PlayerCommand::Volume(_) | PlayerCommand::VolumePreview(_) => {}
            PlayerCommand::Transfer => unreachable!("nothing is transferred here"),
        }
    }

    fn load_song(&mut self, position: u32) {
        self.load += 1;
        self.loading = Some(position);
        self.player.at(position, self.now);
        self.heard.loading = true;
        self.heard.loading_uri = self.player.told().current.map(String::from);
        let current = self.player.spotify.current;
        self.heard.loading_from_queue = current.is_some_and(|slot| slot.from == From::Hand);
        if self.heard.playback == Playback::Stopped {
            self.heard.playback = Playback::Loading;
        }
        self.say_local();
        let at = self.now + self.delay();
        self.later(at, Due::Heard(self.load));
    }

    fn stop(&mut self) {
        self.load += 1;
        self.loading = None;
        self.player.playing = false;
        self.player.at(0, self.now);
        self.heard.loading = false;
        self.heard.loading_uri = None;
        self.heard.playback = Playback::Stopped;
        self.say_local();
    }

    fn say_local(&mut self) {
        let told = self.player.told();
        self.heard.shuffle = told.shuffle;
        self.heard.repeat = told.repeat;
        self.heard.position_ms = self.player.position(self.now);
        self.heard.position_at = None;
        // librespot's list of the songs before, as its state reports it.
        let spotify = &self.player.spotify;
        self.heard.step_back =
            spotify
                .current
                .zip(spotify.behind.last())
                .and_then(|(current, last)| {
                    (last.from != From::Lap).then(|| crate::player::StepBack {
                        from: current.song.into(),
                        to: last.song.into(),
                    })
                });
        if self.loading.is_none() && self.heard.playback != Playback::Stopped {
            self.heard.playback = if self.player.playing {
                self.heard.position_at = Some(Instant::now());
                Playback::Playing
            } else {
                Playback::Paused
            };
        }
        let at = (self.now + 1 + self.dice.below(40) as u64).max(self.local_until);
        self.local_until = at;
        self.later(at, Due::Local(Box::new(self.heard.clone())));
    }

    fn change(&mut self, request: ApiRequest) {
        if self.refuses(&request) {
            let action = match request {
                ApiRequest::Remote { action, .. } => action,
                _ => RemoteAction::Play,
            };
            let result = Err(ApiError::Network("Try again.".into()));
            let at = self.now + self.delay();
            let answer = ApiResponse::Remote { action, result };
            self.later(at, Due::Answer(Box::new(answer)));
            return;
        }
        let now = self.now;
        let before = self.player.told();
        let done = |done: bool| {
            done.then_some(())
                .ok_or_else(|| ApiError::Network("The queue changed.".into()))
        };
        let play = |result| ApiResponse::Remote {
            action: RemoteAction::Play,
            result,
        };
        let response = match request {
            ApiRequest::Remote {
                action: RemoteAction::Play,
                play: Some(request),
                device_id,
                ..
            } => {
                self.plays_on(device_id);
                self.landed = self.undone.then_some((now, now.saturating_sub(1)));
                self.start(request, None);
                play(Ok(()))
            }
            ApiRequest::ShufflePlay {
                play: request,
                shuffle,
                device_id,
                ..
            } => {
                self.plays_on(device_id);
                self.landed = self.undone.then_some((now, now.saturating_sub(1)));
                self.start(request, Some(shuffle));
                play(Ok(()))
            }
            ApiRequest::SetSaved { uris, saved } => {
                for uri in &uris {
                    let song = known(uri);
                    self.liked.retain(|liked| *liked != song);
                    if saved {
                        self.liked.push(song);
                    }
                }
                ApiResponse::SavedChanged {
                    uris,
                    saved,
                    result: Ok(()),
                }
            }
            ApiRequest::QueueJump { index, uri, .. } => {
                let song = known(&uri);
                let jumped = match &mut self.player.mixed {
                    Some(mixed) => {
                        let rows: Vec<Song> = mixed.line.upcoming().map(|row| row.song).collect();
                        let named = [(index, song)];
                        let at = crate::mixed_queue::moved_up(&named, &rows)
                            .first()
                            .copied()
                            .or_else(|| rows.iter().position(|row| *row == song));
                        if index == 0
                            && rows.first() != Some(&song)
                            && mixed.line.current().song == song
                        {
                            // It started by itself before the click arrived.
                            true
                        } else {
                            mixed.finished = false;
                            at.is_some_and(|at| mixed.line.jump(at))
                        }
                    }
                    None => self.player.spotify.jump(index, song),
                };
                if jumped {
                    self.player.playing = true;
                    self.player.at(0, now);
                }
                if !jumped {
                    self.click_failed();
                }
                play(done(jumped))
            }
            ApiRequest::Remote {
                action,
                flag,
                repeat,
                position_ms,
                ..
            } => {
                self.remote(action, flag, &repeat, position_ms);
                let result = Ok(());
                ApiResponse::Remote { action, result }
            }
            ApiRequest::Transfer { device_id, play } => {
                let place = self.player.position(now);
                self.player.at(place, now);
                self.player.playing |= play && self.player.spotify.current.is_some();
                self.plays_on(Some(device_id.clone()));
                ApiResponse::Transferred {
                    device_id,
                    result: Ok(()),
                }
            }
            ApiRequest::MixedOrder {
                ticket,
                order,
                shuffle,
                ahead,
                ..
            } => {
                let dice = &mut self.dice;
                let result = match &mut self.player.mixed {
                    Some(mixed) => {
                        if ticket == mixed.ticket && mixed.line.reorder(order) {
                            mixed.shuffle = shuffle;
                        } else if ahead {
                            mixed.line.deal_ahead(|rows| dice.deal(rows));
                            mixed.shuffle = true;
                        } else {
                            mixed.set_shuffle(shuffle, dice);
                        }
                        Ok(())
                    }
                    None => Err(ApiError::Network("No mixed queue plays.".into())),
                };
                ApiResponse::Remote {
                    action: RemoteAction::Shuffle,
                    result,
                }
            }
            ApiRequest::Reshuffle { .. } => {
                let dice = &mut self.dice;
                match &mut self.player.mixed {
                    Some(mixed) => {
                        mixed.line.deal_ahead(|rows| dice.deal(rows));
                        mixed.shuffle = true;
                    }
                    None => {
                        self.player.spotify.set_shuffle(false, dice);
                        self.player.spotify.set_shuffle(true, dice);
                    }
                }
                ApiResponse::Remote {
                    action: RemoteAction::Shuffle,
                    result: Ok(()),
                }
            }
            ApiRequest::RemoveFromQueue { rows, by_hand, .. } => {
                let mut held: Vec<usize> = Vec::new();
                if let Some(mixed) = &mut self.player.mixed {
                    let line: Vec<Song> = mixed.line.upcoming().map(|row| row.song).collect();
                    let queued = mixed.line.end_of_hand_queued();
                    held = crate::mixed_queue::rows_to_remove(&rows, by_hand, &line, queued);
                    held.sort_unstable();
                    held.dedup();
                    for index in held.iter().rev() {
                        mixed.line.remove(*index);
                    }
                }
                ApiResponse::QueueRemoved {
                    result: done(!held.is_empty()),
                }
            }
            ApiRequest::MoveInQueue { from, to, uri, .. } => {
                let moved = self.player.mixed.as_mut().is_some_and(|mixed| {
                    let manual = mixed.line.manual_len();
                    let row = mixed.line.upcoming().nth(from).map(|row| row.song);
                    from < manual
                        && to <= manual
                        && row == Some(known(&uri))
                        && mixed.line.move_manual(from, to)
                });
                ApiResponse::QueueMoved {
                    result: done(moved),
                }
            }
            ApiRequest::AddToQueue { uri, label, .. } => {
                let added = self.add(known(&uri));
                ApiResponse::QueueAdded {
                    label,
                    result: done(added),
                }
            }
            ApiRequest::AddManyToQueue { request, uris, .. } => {
                let mut due = self.due.iter();
                // One asked for earlier comes later.
                self.old_go_last |= due.any(|(_, _, due)| {
                    matches!(due, Due::Change(ApiRequest::AddManyToQueue { request: other, .. })
                        if *other < request)
                });
                let added = uris.iter().take_while(|uri| self.add(known(uri))).count();
                ApiResponse::QueueBatchAdded {
                    request,
                    added,
                    result: done(added == uris.len()),
                }
            }
            _ => unreachable!("only changes are made here"),
        };
        if self.player.mixed.is_none() && self.player.told() != before {
            let at = now + 20 + self.delay() / 2;
            self.later(at, Due::SoloistChanged);
        }
        let at = now + self.delay();
        self.later(at, Due::Answer(Box::new(response)));
    }

    fn plays_on(&mut self, device: Option<String>) {
        if let Some(device) = device.filter(|_| self.mode != Mode::BuiltIn) {
            self.player.device = if device == OWN { OWN } else { PHONE };
        }
    }

    fn add(&mut self, song: Song) -> bool {
        match &mut self.player.mixed {
            Some(mixed) => mixed.line.add(Row { song, hand: true }),
            None if is_local(song) => {
                // Spotify's queue refuses local files. The app offers one
                // only until it hears that the mixed queue has ended.
                assert!(self.mode == Mode::Mixed, "a local file queued on Spotify");
                self.files_may_go = true;
                self.old_go_last = true;
                return false;
            }
            None => self.player.spotify.queue(song),
        }
        true
    }

    /// `shuffle` is what a Shuffle Play set first. A plain play keeps the
    /// player's.
    fn start(&mut self, request: PlayRequest, shuffle: Option<bool>) {
        let now = self.now;
        // The play itself may bring back the Shuffle Spotify remembers.
        let restores = self.undone
            && self.player.mixed.is_none()
            && (self.always_stale || self.dice.one_in(8));
        let remembered = restores.then(|| self.remembered());
        let kept = self.player.told().shuffle;
        let context = request.context_uri.as_deref().map(known);
        let songs: Vec<Song> = match context {
            Some(context) if request.uris.is_empty() => songs_of(context).to_vec(),
            _ => request.uris.iter().map(|uri| known(uri)).collect(),
        };
        assert!(!songs.is_empty(), "a play of nothing");
        let start = request.offset_position.map(|at| at as usize).or_else(|| {
            let uri = request.offset_uri.as_deref()?;
            songs.iter().position(|song| *song == uri)
        });
        self.player.playing = true;
        if self.mode == Mode::Mixed && (request.mixed || songs.iter().any(|song| is_local(song))) {
            let rows = songs.iter().map(|song| Row { song, hand: false });
            let mut line = Line::new(rows.collect(), start.unwrap_or(0)).expect("a song to start");
            let queued: Vec<Row> = match self.player.mixed.take() {
                Some(previous) => previous.line.into_manual(),
                None => {
                    let queued = self.player.told().hand().into_iter();
                    self.player.spotify = Player::new(self.mode).spotify;
                    queued.map(|song| Row { song, hand: true }).collect()
                }
            };
            line.repeat = match request.repeat.as_deref() {
                Some("track") => Repeat::Track,
                Some("context") => Repeat::Context,
                _ => Repeat::Off,
            };
            queued.into_iter().for_each(|row| line.add(row));
            let shuffle = shuffle.unwrap_or(false);
            let ticket = self.order;
            let mut mixed = MixedPlayer {
                line,
                ticket,
                songs: songs.iter().map(|song| answered(song)).collect(),
                context,
                shuffle,
                finished: false,
            };
            if shuffle {
                mixed.set_shuffle(true, &mut self.dice);
                if let Some(upcoming) = &request.upcoming {
                    let same = |row: &Row, uri: &String| row.song == uri.as_str();
                    mixed.line.put_first(upcoming, same);
                }
            }
            self.player.mixed = Some(mixed);
            self.player.at(request.position_ms, now);
            self.later(now + 5, Due::MixedPlayback(true));
            self.later(now + 5, Due::SoloistChanged);
            return;
        }
        // After reopening, too: the app still holds those of a mixed queue.
        self.files_may_go |= self.mode == Mode::Mixed;
        if let Some(previous) = self.player.mixed.take() {
            if self.undone {
                // The mixed queue hands Soloist back its own options.
                let spotify = &mut self.player.spotify;
                spotify.shuffle = previous.shuffle;
                spotify.repeat_context = previous.line.repeat == Repeat::Context;
                spotify.repeat_track = previous.line.repeat == Repeat::Track;
            }
            self.old_go_last = true;
            self.later(now + 5, Due::MixedPlayback(false));
        }
        // Assumed before: a plain play turns Shuffle off.
        let kept = kept && self.undone;
        let shuffle = remembered.or(shuffle).unwrap_or(kept);
        let modes = (shuffle, self.player.told().repeat);
        self.player
            .spotify
            .load(context, songs, start, modes, &mut self.dice);
        self.player.at(request.position_ms, now);
    }

    fn remote(&mut self, action: RemoteAction, flag: bool, repeat: &str, position: u32) {
        let now = self.now;
        let place = self.player.position(now);
        let repeat_one = self.player.spotify.repeat_track;
        let dice = &mut self.dice;
        let mut restart = None;
        match (action, &mut self.player.mixed) {
            (RemoteAction::Next, Some(mixed)) => {
                mixed.finished = !mixed.line.advance(false);
                self.player.playing = !mixed.finished;
                restart = Some(0);
            }
            (RemoteAction::Next, None) => {
                // Assumed: Next past the end stops there.
                self.player.playing = self.player.spotify.advance();
                restart = Some(0);
            }
            (RemoteAction::Previous, Some(mixed)) => {
                if std::mem::take(&mut mixed.finished) {
                    self.player.playing = true;
                }
                if place <= 3_000 {
                    let left = *mixed.line.current();
                    if mixed.line.previous() && left.hand {
                        self.returning.push(left.song);
                    }
                }
                restart = Some(0);
            }
            (RemoteAction::Previous, None) => {
                if place <= 3_000 {
                    self.player.spotify.back();
                }
                restart = Some(0);
            }
            (RemoteAction::Play | RemoteAction::Pause, mixed) => {
                let playing = action == RemoteAction::Play;
                let over = mixed
                    .as_mut()
                    .is_some_and(|mixed| playing && std::mem::take(&mut mixed.finished));
                restart = Some(if over { 0 } else { place });
                let empty = mixed.is_none() && self.player.spotify.current.is_none();
                self.player.playing = playing && !empty;
            }
            (RemoteAction::Seek, _) => restart = Some(position),
            (RemoteAction::Shuffle, Some(mixed)) => mixed.set_shuffle(flag, dice),
            (RemoteAction::Shuffle, None) => self.player.spotify.set_shuffle(flag, dice),
            (RemoteAction::Repeat, Some(mixed)) => {
                mixed.line.repeat = match RepeatMode::from_api(repeat) {
                    RepeatMode::Off => Repeat::Off,
                    RepeatMode::Context => Repeat::Context,
                    RepeatMode::Track => Repeat::Track,
                };
            }
            (RemoteAction::Repeat, None) => {
                self.player.spotify.set_repeat(RepeatMode::from_api(repeat));
            }
            (RemoteAction::Volume { .. }, _) => {}
        }
        if let Some(position) = restart {
            self.player.at(position, now);
        }
        if repeat_one && action != RemoteAction::Repeat {
            self.repeat_one_ended();
        }
    }

    /// A skip that reached the player after Repeat a song was chosen, on a
    /// phone or here, ends it there: the app is right to show that.
    fn repeat_one_ended(&mut self) {
        if self.player.spotify.repeat_track {
            return;
        }
        for repeat in [&mut self.tapped.1, &mut self.pinned.1] {
            if *repeat == Some(RepeatMode::Track) {
                *repeat = None;
            }
        }
    }

    fn song_ends(&mut self) {
        if !self.player.playing || self.loading.is_some() {
            return;
        }
        let before = self.player.told().hand().len();
        if self.mode == Mode::BuiltIn {
            if self.player.spotify.repeat_track || self.player.spotify.advance() {
                self.load_song(0);
            } else {
                self.stop();
            }
        } else if let Some(mixed) = &mut self.player.mixed {
            if !mixed.line.advance(true) {
                mixed.finished = true;
                self.player.playing = false;
            }
            self.player.at(0, self.now);
            self.later(self.now + 5, Due::MixedPlayback(true));
            self.later(self.now + 5, Due::SoloistChanged);
        } else {
            if !self.player.spotify.repeat_track {
                self.player.playing = self.player.spotify.advance();
            }
            self.player.at(0, self.now);
            let at = self.now + 20 + self.delay() / 2;
            self.later(at, Due::SoloistChanged);
        }
        self.unsure = true;
        // A move names its row by its place, which just moved.
        self.raced |= self
            .due
            .iter()
            .any(|(_, _, due)| matches!(due, Due::Change(ApiRequest::MoveInQueue { .. })));
        self.starting += before.saturating_sub(self.player.told().hand().len());
        self.remember();
    }

    // The listener's side

    fn act(&mut self, act: Act) -> Outcome {
        let before = self.facts();
        let rows = self.shown().unwrap_or_default();
        let queued = self.app.queued_rows_len();
        let label = |song: Song| short(song).to_string();
        if !self.started
            && !matches!(
                act,
                Act::Start(..)
                    | Act::StartHeader(_)
                    | Act::ShufflePlay(_)
                    | Act::Switch
                    | Act::Limit(_)
            )
        {
            // What a player does with a queue before it ever played is not
            // written down anywhere here.
            return Ok(());
        }
        // A song started that the app has not heard of yet.
        let behind = self.starting > 0
            // Nor which queued song Previous put back.
            || (self.mode == Mode::Mixed && self.unsure && self.gone_back);
        // Adding the very song that has just started, unheard of as well.
        let unheard = self.player.told().current;
        let unheard = unheard.filter(|song| self.playing_shown() != Some(*song));
        let resuming = self.app.resume_only();
        self.unclaimed |= self.guest_unclear(act);
        let behind = behind || unheard.is_some_and(|song| GUESTS.contains(&song));
        match act {
            Act::Wait => {}
            Act::Next => {
                if self.mode == Mode::Mixed && !resuming {
                    // Pressed before the mixed queue gives way, it takes the
                    // top song off while the queue is being handed over.
                    let mut due = self.due.iter();
                    self.raced |= due
                        .any(|(_, _, due)| matches!(due, Due::Change(change) if replaces(change)));
                    // Previous has yet to say which queued song waits again.
                    self.raced |= self.unsure && self.gone_back;
                }
                // The app cannot tell that its song has to wait on.
                self.unclaimed |= self.guest_ahead(&rows);
                let held = self.app.skips_after_adds.len();
                let elsewhere = self.app.saved_rows_elsewhere();
                if !self.app.mixed_left.is_empty() {
                    // The plain player has yet to be given them, so Next
                    // leads past them all.
                    self.skip_failed = true;
                }
                self.apply(Action::Next);
                // The top row goes at once, or when the app learns what plays.
                if elsewhere {
                    // The phone has none of the songs on show.
                    self.popped.push(None);
                } else if !resuming {
                    self.pressed.push((self.now, RemoteAction::Next));
                    let listed = self.app.queue.get().is_some();
                    let top = match listed {
                        true => mine(&rows[..queued.min(1)]).first().copied(),
                        false => self.wanted.first().copied(),
                    };
                    self.popped.push(top);
                    if self.app.skips_after_adds.len() > held && (queued > 0 || !listed) {
                        self.taken.extend(self.wanted.first());
                    }
                    self.starting += usize::from(!self.wanted.is_empty());
                    self.went(&rows, queued);
                }
            }
            Act::Previous => {
                self.gone.clear();
                self.unsure = true;
                self.gone_back = true;
                self.apply(Action::Previous);
            }
            Act::TogglePlay => {
                let playing = self.app.now_playing().is_some_and(|now| now.playing);
                if self.app.queue_remembered && !playing {
                    // Starts the saved playlist again.
                    self.never_sent();
                }
                self.apply(Action::TogglePlay);
                if playing && !resuming {
                    self.pressed.push((self.now, RemoteAction::Pause));
                }
            }
            Act::ToggleShuffle => {
                self.gone.clear();
                self.unsure = true;
                let line = self
                    .app
                    .mixed_line
                    .as_ref()
                    .map(|shown| shown.line.line.clone());
                let pending = self.app.mixed_order_pending;
                self.apply(Action::ToggleShuffle);
                if self.undone {
                    // Whether this press dealt an order here: a new line, or
                    // one sent that happens to keep the order on show.
                    let dealt = self.app.mixed_line.as_ref().map(|shown| &shown.line.line);
                    let sent = !pending && self.app.mixed_order_pending;
                    self.shuffle_shown_at_once(
                        dealt.is_some() && (sent || dealt != line.as_ref()),
                    )?;
                }
            }
            Act::ShuffleQueue => {
                self.queue_shuffled = self.app.can_shuffle_queue();
                if self.queue_shuffled {
                    self.unsure = true;
                    if !self.app.mixed_playback {
                        // Spotify deals the whole playlist again.
                        self.gone.clear();
                    }
                    self.apply(Action::ShuffleQueue);
                }
            }
            Act::Repeat(roll) => {
                self.gone.clear();
                self.unsure = true;
                let modes = [RepeatMode::Off, RepeatMode::Context, RepeatMode::Track];
                self.apply(Action::SetRepeat(modes[roll % 3]));
            }
            Act::Add(roll) => {
                let song = QUEUED[roll % QUEUED.len()];
                if self.may_add(&[song]) {
                    self.set_aside();
                    self.apply(Action::AddToQueue {
                        uri: song.into(),
                        label: label(song),
                    });
                    self.wanted.push(song);
                    self.raced |= unheard == Some(song);
                }
            }
            Act::AddMany(roll) => {
                // The same song twice in one choice is wanted twice.
                let picked = [roll, roll / 7, roll].map(|roll| QUEUED[roll % QUEUED.len()]);
                if self.may_add(&picked) {
                    self.set_aside();
                    let songs = picked.iter().map(|s| (s.to_string(), label(s))).collect();
                    self.apply(Action::QueueMany { songs });
                    self.wanted.extend(picked);
                    self.raced |= unheard.is_some_and(|song| picked.contains(&song));
                }
            }
            Act::PlayNext(roll) | Act::Insert(roll, _) => {
                let song = QUEUED[roll % QUEUED.len()];
                if self.app.queue_locally_reorderable() && self.may_add(&[song]) {
                    let items = vec![item(song)];
                    let position = match act {
                        Act::Insert(_, at) => at % (queued + 1),
                        _ => 0,
                    };
                    self.apply(match act {
                        Act::PlayNext(_) => Action::PlayNext { items },
                        _ => Action::InsertInQueue { items, position },
                    });
                    self.raced |= behind;
                    let place = mine(&rows[..position.min(rows.len())]).len();
                    self.wanted.insert(place.min(self.wanted.len()), song);
                }
            }
            Act::Remove(roll) => {
                let index = roll % rows.len().max(1);
                if self.app.can_remove_from_queue(index) {
                    self.apply(Action::RemoveFromQueue {
                        rows: vec![(index, rows[index].into())],
                    });
                    self.raced |= behind;
                    let place = mine(&rows[..index]).len();
                    let ours = index < queued && !GUESTS.contains(&rows[index]);
                    if ours && place < self.wanted.len() {
                        self.wanted.remove(place);
                    }
                }
            }
            Act::Move(from, to) => {
                let (from, to) = (from % queued.max(1), to % (queued + 1));
                if self.app.queued_rows_movable()
                    && queued == self.wanted.len()
                    && queued > 1
                    && to != from
                    && to != from + 1
                {
                    self.apply(Action::MoveInQueue { from, to });
                    self.raced |= behind;
                    let song = self.wanted.remove(from);
                    let at = if to > from { to - 1 } else { to };
                    self.wanted.insert(at, song);
                }
            }
            Act::Clear => {
                if self.app.can_clear_queue() {
                    self.apply(Action::ClearQueue);
                    self.raced |= behind;
                    self.wanted.clear();
                }
            }
            Act::Undo => self.undo(),
            Act::ClickRow(roll) => {
                if !rows.is_empty() {
                    let index = roll % rows.len();
                    // The row may name a song that has started by now.
                    self.raced |= behind;
                    self.unclaimed |= self.guest_ahead(&rows);
                    self.pressed.clear();
                    if self.app.skips_after_adds.is_empty() {
                        self.taken.clear();
                    }
                    self.gone.clear();
                    self.unsure = true;
                    let alone = self.app.plays_rows_alone();
                    // A row of the old playlist, clicked before the new one
                    // is listed, names nothing the player can look for.
                    self.unclaimed |= !alone && self.unsure_rows() && index >= queued;
                    let on_phone = self.app.target() == Target::Remote(Some(PHONE.into()));
                    // A playlist row, not a queued one: a queued row plays
                    // that song, which leaves the queue.
                    let phone_holds =
                        on_phone && !self.app.manual_queue.is_empty() && index >= queued;
                    self.apply(Action::PlayFromRow {
                        context: RowContext::Queue,
                        uri: rows[index].into(),
                        index: index as u32,
                    });
                    if alone {
                        // Those still on their way come after all.
                        self.unclaimed |= self.adding();
                        // Those queued on the phone are in its queue, which
                        // a play there keeps.
                        if !phone_holds {
                            self.wanted.clear();
                        }
                        self.plain_rows = rows[index..].to_vec();
                    } else if self.shown().is_some_and(|now| now != rows) {
                        let skipped = mine(&rows[..=index]).len().min(self.wanted.len());
                        self.clicked = self.wanted.drain(..skipped).collect();
                        if self.app.target() == Target::Remote(Some(PHONE.into())) {
                            // One Next for each row.
                            let songs = rows[..=index].iter().enumerate().map(|(at, song)| {
                                (at < queued && !GUESTS.contains(song)).then_some(*song)
                            });
                            self.popped.extend(songs);
                            if !self.app.skips_after_adds.is_empty() {
                                self.taken.extend(&self.clicked);
                            }
                        }
                        self.starting = self.starting.min(self.wanted.len());
                    }
                }
            }
            Act::Start(roll, place) => {
                let context = self.context(roll);
                let songs = songs_of(context);
                let at = place % songs.len();
                self.starts(Action::PlayContext {
                    uri: context.into(),
                    offset_uri: Some(songs[at].into()),
                    offset_index: None,
                });
            }
            Act::StartHeader(roll) => {
                let uri = self.context(roll).into();
                self.starts(Action::PlayContext {
                    uri,
                    offset_uri: None,
                    offset_index: None,
                });
            }
            Act::ShufflePlay(roll) => {
                let context = self.context(roll);
                self.starts(Action::ShufflePlay(context.into()));
            }
            Act::SongEnds => self.song_ends(),
            // The phone would play on.
            Act::Reopen if self.app.target() == Target::Remote(Some(PHONE.into())) => {}
            Act::Reopen => self.reopen(),
            Act::ReopenByPhone if self.mode != Mode::Mixed && self.player.device == OWN => {
                self.reopen();
                self.phone_paused()?;
            }
            Act::ReopenByPhone => {}
            Act::Refuse => self.refusals += 1,
            Act::Switch => {
                if self.mode == Mode::Soloist && self.player.spotify.current.is_some() {
                    let to = if self.app.targets_own_soloist() {
                        PHONE
                    } else {
                        OWN
                    };
                    self.never_sent();
                    self.gone.clear();
                    self.unsure = true;
                    self.started = true;
                    // With Play pressed, it plays there.
                    let playing = self.app.now_playing().is_some_and(|now| now.playing);
                    self.saved_may_go |= to == PHONE && self.saved > 0 && playing;
                    self.apply(Action::Transfer(to.into()));
                }
            }
            Act::Elsewhere(roll) => {
                let guest = GUESTS[roll % GUESTS.len()];
                let told = self.player.told();
                if self.mode != Mode::Mixed
                    && told.current.is_some()
                    && told.current != Some(guest)
                    && !told.rows.iter().any(|(song, _)| *song == guest)
                {
                    self.player.spotify.queue(guest);
                    self.unsure = true;
                    self.remember();
                    if self.mode == Mode::Soloist && self.player.device == OWN {
                        self.later(self.now + 20, Due::SoloistChanged);
                    }
                }
            }
            Act::AddRelinked => {
                if self.mode == Mode::Soloist && self.may_add(&[RELINKED]) {
                    self.set_aside();
                    self.apply(Action::AddToQueue {
                        uri: RELINKED.into(),
                        label: label(RELINKED),
                    });
                    self.wanted.push(RELINKED);
                }
            }
            Act::Limit(roll) => {
                self.limited_until = self.now + 5_000 + 1_800 * roll as u64;
            }
            Act::Tap(roll) => self.tap(roll),
            Act::Like => {
                if let Some(song) = self.playing_shown().filter(|song| !is_local(song)) {
                    // The heart asked whether the song is liked when it
                    // came on screen.
                    self.app.request_contains(vec![song.into()]);
                    self.collect();
                    self.liked_song = Some(song);
                    self.apply(Action::ToggleSaved(song.into()));
                }
            }
        }
        self.collect();
        self.note(|session| format!("         app: {}", session.screen()));
        self.hold(act, before);
        self.look()
    }

    /// Shuffle or Repeat changed on a phone. Assumed: not within the five
    /// seconds after the listener set it here, when the app takes any change
    /// for the echo of its own.
    fn tap(&mut self, roll: usize) {
        let quiet = |at: Option<Instant>| at.is_none_or(|at| at.elapsed() > Duration::from_secs(6));
        let spotify = &mut self.player.spotify;
        if self.player.mixed.is_some() || spotify.current.is_none() {
            return;
        }
        if roll.is_multiple_of(2) {
            if !quiet(self.app.shuffle_set_at) {
                return;
            }
            let on = !spotify.shuffle;
            spotify.set_shuffle(on, &mut self.dice);
            self.tapped.0 = Some(on);
            self.pinned.0 = None;
            self.gone.clear();
        } else {
            if !quiet(self.app.repeat_set_at) {
                return;
            }
            let modes = [RepeatMode::Off, RepeatMode::Context, RepeatMode::Track];
            let now = self.player.told().repeat;
            let next = modes[(modes.iter().position(|mode| *mode == now).unwrap_or(0) + 1) % 3];
            self.player.spotify.set_repeat(next);
            self.tapped.1 = Some(next);
            self.pinned.1 = None;
            self.gone.clear();
        }
        self.unsure = true;
        self.note(|_| "  phone: tapped".into());
        self.remember();
        if self.mode == Mode::BuiltIn {
            self.say_local();
        } else if self.player.device == OWN {
            self.later(self.now + 20, Due::SoloistChanged);
        }
    }

    fn apply(&mut self, action: Action) {
        self.app.apply(action, self.ctx);
    }

    /// Right after Shuffle is pressed, in the same frame, the button shows
    /// the choice and Next up the order that will play: worked out here
    /// for the mixed queue, and for a player that deals its own order,
    /// rows shown as passing until it is read.
    fn shuffle_shown_at_once(&mut self, dealt_here: bool) -> Outcome {
        let chosen = self.app.shuffle_wanted;
        if let Some(now) = self.app.now_playing()
            && now.shuffle != chosen
        {
            return Err(format!(
                "the Shuffle button still shows {} after it was turned {}",
                on_off(now.shuffle),
                on_off(chosen)
            ));
        }
        let Some(rows) = self.shown() else {
            return Ok(());
        };
        if self.app.next_up_settling() {
            return Ok(());
        }
        if dealt_here {
            let (Some(shown), Some(mixed)) = (&self.app.mixed_line, &self.player.mixed) else {
                return Ok(());
            };
            // Judged when the line the app worked from is still the
            // player's: then the rows on show are what will play.
            let dealt = &shown.line.line;
            let line = mixed.line.line();
            if shown.line.ticket != mixed.ticket
                || line.reordered(dealt.order.clone()).as_ref() != Some(dealt)
            {
                return Ok(());
            }
            let plays: Vec<Song> = dealt
                .upcoming()
                .take(LISTED)
                .filter_map(|index| mixed.line.item(index).map(|row| row.song))
                .collect();
            let listed = rows.iter().take(LISTED).copied().collect::<Vec<_>>();
            if listed != plays {
                return Err(format!(
                    "Shuffle turned {} shows {} at once, the mixed queue plays {}",
                    on_off(chosen),
                    shorts(&listed),
                    shorts(&plays)
                ));
            }
            return Ok(());
        }
        let ahead = &rows[self.app.queued_rows_len().min(rows.len())..];
        let orders = ahead.iter().collect::<HashSet<_>>().len() > 1;
        if orders
            && self.app.now_playing().is_some()
            && !self.app.resume_only()
            && !self.app.queue_remembered
        {
            return Err(format!(
                "Shuffle turned {} left Next up showing {} as settled",
                on_off(chosen),
                shorts(ahead)
            ));
        }
        Ok(())
    }

    /// Whether the rows on show are those of a playlist played before.
    fn unsure_rows(&self) -> bool {
        let rows = self.shown().unwrap_or_default();
        let told = self.player.told().listed();
        rows[self.app.queued_rows_len()..]
            .iter()
            .any(|song| !told.contains(song))
    }

    /// The context row Next took must not return by itself.
    fn went(&mut self, rows: &[Song], queued: usize) {
        if queued == 0
            && !self.unsure
            && let Some((top, rest)) = rows.split_first()
            && !rest.contains(top)
            && self.player.told().repeat == RepeatMode::Off
            && self.shown().is_some_and(|now| now.len() + 1 == rows.len())
        {
            self.gone.push(top);
        }
    }

    fn undo(&mut self) {
        let undo = self.app.toasts.iter().position(|toast| {
            let action = toast.action.as_ref().map(|button| &button.action);
            matches!(action, Some(Action::RestoreQueue { .. }))
        });
        let Some(Action::RestoreQueue { songs }) = undo
            .and_then(|at| self.app.toasts.remove(at).action)
            .map(|button| button.action)
        else {
            return;
        };
        for (uri, _) in &songs {
            let song = known(uri);
            // Another app's song comes back as well, but every check leaves
            // those out of what was queued here.
            if self.app.can_queue(song) && !GUESTS.contains(&song) {
                self.wanted.push(song);
                self.added_at.insert(song, self.now);
            }
        }
        self.apply(Action::RestoreQueue { songs });
    }

    fn context(&self, roll: usize) -> Song {
        if self.mode != Mode::Mixed {
            return CONTEXTS[roll % 4].0;
        }
        // Most plays are of a playlist with local files.
        match roll % 8 {
            0..=2 => MIXED,
            3..=4 => MIXED_REPEATS,
            other => [PLAYLIST, REPEATS, ALBUM][other - 5],
        }
    }

    /// Whether these songs can be queued now, and noted as queued.
    fn may_add(&mut self, songs: &[Song]) -> bool {
        let refused = songs.iter().any(|song| !self.app.can_queue(song))
            || self.wanted.len() > 12
            // What Spotify does with an add while no player is active is not
            // written down anywhere here.
            || (self.mode == Mode::BuiltIn && !self.app.local.is_active())
            // A second click within a moment is a double click, which
            // counts once.
            || songs.iter().any(|song| {
                let at = self.added_at.get(song);
                at.is_some_and(|at| self.now - at < 1_700)
            })
            // The app counts that moment from Spotify's confirmation.
            || songs.iter().any(|song| {
                let at = self.added_at.get(song);
                let mut pending = self.app.pending_queue_adds.iter();
                at.is_some_and(|at| self.now - at < 8_000)
                    && pending.any(|add| {
                        add.item.uri() == *song && add.at.elapsed() < QUEUE_ADD_DEBOUNCE
                    })
            });
        if !refused {
            let now = self.now;
            self.added_at.extend(songs.iter().map(|song| (*song, now)));
        }
        !refused
    }

    fn starts(&mut self, action: Action) {
        self.saved_may_go |= !self.app.resume_queue.is_empty();
        self.plain_rows.clear();
        self.never_sent();
        self.gone.clear();
        self.unsure = true;
        self.started = true;
        // Until the new list is here, the old rows stay.
        let queued = self.app.queued_rows_len();
        for song in self.shown().unwrap_or_default().split_off(queued) {
            self.listed_below.insert(song, self.now);
        }
        self.apply(action);
    }

    fn reopen(&mut self) {
        let hand = match self.shown() {
            Some(mut rows) => {
                rows.truncate(self.app.queued_rows_len());
                rows
            }
            None => {
                let hand = self.app.queued_by_hand().iter();
                hand.map(|song| known(song)).collect()
            }
        };
        let hand = mine(&hand);
        let mut rows = self.player.told().listed().into_iter();
        let guests = rows.any(|song| GUESTS.contains(&song));
        self.pressed.clear();
        self.taken.clear();
        self.limited_until = 0;
        self.app.save_session();
        self.app.flush_files();
        self.app.backend.shutdown();
        self.app = open(self.mode, self.root);
        self.due.clear();
        self.commands_until = self.now;
        self.engine_until = self.now;
        self.writes_until = self.now;
        self.local_until = self.now;
        self.load += 1;
        self.loading = None;
        // Soloist opens on its last song, paused, with nothing ahead.
        let last = self.player.told().current.filter(|song| !is_local(song));
        self.player = Player::new(self.mode);
        if self.mode != Mode::BuiltIn {
            let spotify = &mut self.player.spotify;
            spotify.original = last.into_iter().collect();
            spotify.unshuffle();
            spotify.current = spotify.order.first().copied();
            spotify.fill = 1;
        }
        self.heard = self.app.local.clone();
        self.lines = vec![(self.now, QueueLine::default())];
        self.reports.clear();
        self.follower = QueueFollower::default();
        self.past = vec![(self.now, self.player.told(), 0)];
        self.asked_queue = self.now;
        self.asked_state = self.now;
        self.saved = hand.len();
        self.wanted = hand;
        self.starting = 0;
        self.returning.clear();
        self.popped.clear();
        self.clicked.clear();
        self.aside.clear();
        self.skip_failed = false;
        self.gone.clear();
        self.unsure = true;
        self.started = self.app.resume_track.is_some();
        self.saved_may_go = false;
        self.files_may_go = false;
        self.old_go_last = false;
        // What the list could not tell is saved like that.
        self.unclaimed &= guests;
        self.split_unclear = false;
        self.gone_back = false;
        self.was_loaded = self.app.queue.get().is_some();
        self.added_at.clear();
        // The app opens on what it saved.
        self.held.clear();
        self.pinned = (None, None);
        self.tapped = (None, None);
        self.landed = None;
    }

    /// Everything on its way arrives, and nothing else happens for a while.
    fn settle(&mut self) -> Outcome {
        self.calm = true;
        self.pass(self.now + 45_000)?;
        while self.adding() || self.now < self.writes_until + 45_000 {
            self.pass(self.now.max(self.writes_until) + 45_000)?;
        }
        self.calm = false;
        self.compare()
    }

    fn compare(&mut self) -> Outcome {
        if self.app.now_playing_live().is_none() {
            // Nothing plays: the list is what was saved.
            return Ok(());
        }
        let paused = self.app.queue_remembered && !self.player.playing;
        if paused || !self.app.resume_queue.is_empty() {
            // Nothing has played since the app opened: the songs still wait.
            let saved: Vec<Song> = self
                .app
                .queued_by_hand()
                .iter()
                .map(|song| known(song))
                .collect();
            if !self.raced && !self.unclaimed && mine(&saved) != self.wanted {
                let kept = shorts(&self.wanted);
                return Err(format!("the saved {kept} changed while nothing played"));
            }
            return Ok(());
        }
        let told = self.player.told();
        // A song played on its own is a context of one, which this computer's
        // player loads unshuffled on purpose (a shuffled one used up a song
        // queued after it under Repeat). Shuffle has nothing to order there,
        // and the app keeps the listener's for what plays next.
        let alone = self.mode == Mode::BuiltIn
            && told
                .context
                .is_some_and(|context| context.starts_with("spotify:track:"));
        let plays_shuffle = told.shuffle || (alone && self.app.shuffle_wanted);
        if self.undone
            && (plays_shuffle, told.repeat) != (self.app.shuffle_wanted, self.app.repeat_wanted)
        {
            return Err(format!(
                "the app shows Shuffle {} and Repeat {:?}, the player plays Shuffle {} and Repeat {:?}",
                on_off(self.app.shuffle_wanted),
                self.app.repeat_wanted,
                on_off(told.shuffle),
                told.repeat
            ));
        }
        let hand = told.hand();
        // The rows may not have told which of the same songs started.
        let most = self.starting.min(self.wanted.len());
        let started = (0..=most).any(|started| self.wanted[started..] == hand);
        let kept = self.skip_failed || self.wanted == hand || (self.split_unclear && started);
        self.skip_failed = false;
        if !self.raced && !self.unclaimed && !kept {
            return Err(format!(
                "{} were queued and wait, but the player holds {}",
                shorts(&self.wanted),
                shorts(&hand)
            ));
        }
        self.wanted.clone_from(&hand);
        self.starting = 0;
        self.returning.clear();
        // With the playing song queued as well, the rows may be right and the
        // split between them a copy off: answers do not mark queued rows.
        self.split_unclear |= std::mem::take(&mut self.raced)
            && (told.current.is_some_and(|song| hand.contains(&song))
                // Or the playlist's next song is one the app had queued.
                || told.listed().get(hand.len()).is_some_and(|song| {
                    self.app.manual_queue.iter().any(|queued| queued == song)
                }));
        self.split_unclear &= !hand.is_empty() || !self.app.manual_queue.is_empty();
        self.gone_back = false;
        self.saved_may_go = false;
        self.files_may_go = false;
        self.old_go_last = false;
        let shown = self.shown().unwrap_or_default();
        let mut played_once: Vec<PlayableItem> = told
            .listed()
            .into_iter()
            .map(crate::mixed_playback::item_from_uri)
            .collect();
        if told.repeat == RepeatMode::Off && self.player.mixed.is_none() {
            // librespot can deal the list again with Repeat off. The app
            // takes that for padding and hides it.
            let current = told.current.unwrap_or_default();
            App::drop_wraparound(&mut played_once, told.queued(), current);
        }
        let played_once: Vec<Song> = played_once.iter().map(|row| known(row.uri())).collect();
        if shown != told.listed() && shown != played_once {
            return Err(format!(
                "the list settled on {}, but {} play",
                shorts(&shown),
                shorts(&told.listed())
            ));
        }
        let held = self.app.queued_by_hand().iter();
        let held: Vec<Song> = held.map(|song| known(song)).collect();
        if self.unclaimed || self.split_unclear {
            // Once they agree again, they have to go on agreeing.
            self.unclaimed &= mine(&held) != hand || self.app.queued_rows_len() != told.queued();
            return Ok(());
        }
        if mine(&held) != hand {
            return Err(format!(
                "the app holds {} as queued, the player {}",
                shorts(self.app.queued_by_hand()),
                shorts(&hand)
            ));
        }
        let guests = shown.iter().any(|song| GUESTS.contains(song));
        let above = shown.len().min(self.app.queued_rows_len());
        let split = if guests {
            // Nothing says that the others were queued.
            mine(&shown[..above]) == hand
        } else {
            self.app.queued_rows_len() == told.queued()
        };
        if !split {
            return Err(format!(
                "Playing next holds {} rows of {}, not {}",
                self.app.queued_rows_len(),
                shorts(&shown),
                told.queued()
            ));
        }
        if self.playing_shown() != told.current {
            return Err(format!(
                "{:?} shows as playing, not {:?}",
                self.app.current_track_uri(),
                told.current
            ));
        }
        Ok(())
    }

    fn run(&mut self, script: &[Step]) -> Outcome {
        for (index, step) in script.iter().enumerate() {
            self.dice = Dice::new(step.luck);
            seed_dice(step.luck);
            self.note(|_| format!("step {index}: {:?}", step.act));
            self.act(step.act)
                .and_then(|()| self.pass(self.now + step.then))
                .and_then(|()| {
                    // Now and then the listener only listens.
                    if step.luck % 7 == 0 {
                        self.settle()
                    } else {
                        Ok(())
                    }
                })
                .map_err(|error| format!("after step {index} ({:?}): {error}", step.act))?;
        }
        self.dice = Dice::new(99);
        self.settle()
            .map_err(|error| format!("at the end: {error}"))
    }
}

fn replaces(request: &ApiRequest) -> bool {
    matches!(
        request,
        ApiRequest::Remote {
            action: RemoteAction::Play,
            play: Some(_),
            ..
        } | ApiRequest::ShufflePlay { .. }
            | ApiRequest::QueueJump { .. }
    )
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

fn brief(value: &impl std::fmt::Debug) -> String {
    let text = format!("{value:?}");
    let end = text.find("local_playlist").unwrap_or(text.len());
    text[..end].chars().take(220).collect()
}

fn answer(response: &ApiResponse) -> String {
    match response {
        ApiResponse::Queue {
            seq,
            result: Ok(queue),
        }
        | ApiResponse::MixedQueue { seq, queue, .. } => {
            let current = queue.currently_playing.as_ref();
            let rows: Vec<&str> = queue.queue.iter().map(PlayableItem::uri).collect();
            format!(
                "Queue {seq}: {} | {}",
                current.map_or("-", |item| short(item.uri())),
                shorts(&rows)
            )
        }
        ApiResponse::PlaybackState {
            seq,
            result: Ok(Some(state)),
        } => {
            let current = state.item.as_ref();
            format!(
                "State {seq}: {} playing {}, shuffle {}, repeat {}",
                current.map_or("-", |item| short(item.uri())),
                state.is_playing,
                state.shuffle_state,
                state.repeat_state
            )
        }
        other => brief(other),
    }
}

/// Plays one session, and says what went wrong with the log that led there.
fn play(
    mode: Mode,
    script: &[Step],
    root: &std::path::Path,
    ctx: &egui::Context,
    log: bool,
    always_stale: bool,
) -> Result<(), (String, Vec<String>)> {
    // A folder of its own: the last app may still be writing to the others.
    static FOLDER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let folder = FOLDER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root = &root.join(folder.to_string());
    // Simulated time alone passes, however long the computer takes.
    crate::clock::stop();
    let mut session = Session::new(mode, root, ctx);
    session.log = log.then(Vec::new);
    session.always_stale = always_stale;
    session.undone |= always_stale;
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| session.run(script)))
        .unwrap_or_else(|panic| {
            let text = panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|text| text.to_string()));
            Err(format!("panicked: {}", text.unwrap_or_default()))
        });
    session.app.backend.shutdown();
    let log = session.log.take().unwrap_or_default();
    drop(session);
    let _ = std::fs::remove_dir_all(root);
    outcome.map_err(|error| (error, log))
}

/// Drops steps for as long as the session still goes wrong.
fn shrink(
    mode: Mode,
    mut script: Vec<Step>,
    root: &std::path::Path,
    ctx: &egui::Context,
) -> Vec<Step> {
    let mut size = script.len().div_ceil(2);
    loop {
        let mut at = 0;
        let mut dropped = false;
        while at < script.len() {
            let mut fewer = script.clone();
            fewer.drain(at..(at + size).min(script.len()));
            if play(mode, &fewer, root, ctx, false, false).is_err() {
                script = fewer;
                dropped = true;
            } else {
                at += size;
            }
        }
        if size > 1 {
            size = size.div_ceil(2);
        } else if !dropped {
            return script;
        }
    }
}

/// `QUEUE_SIM_UNDONE=1` adds what may undo the listener's choices, and
/// checks that nothing does. Off by default until the app passes it.
fn undone() -> bool {
    std::env::var("QUEUE_SIM_UNDONE").is_ok_and(|on| on != "0")
}

fn number(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.parse().ok()
}

/// The first seed and the number of sessions of one shard out of `shards`,
/// which split the sessions from `first` between them in turn. Every shard
/// of one run plays different seeds, and together they play them all.
fn shard(first: u64, sessions: u64, shard: u64, shards: u64) -> (u64, u64) {
    let shards = shards.max(1);
    assert!(
        shard < shards,
        "QUEUE_SIM_SHARD counts from 0 to QUEUE_SIM_SHARDS - 1"
    );
    let each = sessions.div_ceil(shards);
    let start = (shard * each).min(sessions);
    (first + start, each.min(sessions - start))
}

#[test]
fn shards_share_out_every_seed_once() {
    let mut seeds = Vec::new();
    for at in 0..7 {
        let (first, sessions) = shard(5, 100, at, 7);
        seeds.extend(first..first + sessions);
    }
    assert_eq!(seeds, (5..105).collect::<Vec<_>>());
    assert_eq!(shard(1, 120, 0, 1), (1, 120));
}

fn listen(mode: Mode, name: &str) {
    if std::env::var("QUEUE_SIM_MODE").is_ok_and(|only| only != name) {
        return;
    }
    let (first, sessions) = shard(
        number("QUEUE_SIM_SEED").unwrap_or(1),
        number("QUEUE_SIM_SESSIONS").unwrap_or(120),
        number("QUEUE_SIM_SHARD").unwrap_or(0),
        number("QUEUE_SIM_SHARDS").unwrap_or(1),
    );
    let most = number("QUEUE_SIM_FAILURES").unwrap_or(1) as usize;
    let threads = number("QUEUE_SIM_THREADS").unwrap_or(2);
    let next = std::sync::atomic::AtomicU64::new(first);
    let failures = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for thread in 0..threads {
            let (next, failures) = (&next, &failures);
            scope.spawn(move || {
                let root = std::env::temp_dir().join(format!(
                    "spotifast-queue-sim-{name}-{}-{thread}",
                    std::process::id()
                ));
                let ctx = egui::Context::default();
                let _ = std::fs::remove_dir_all(&root);
                loop {
                    let seed = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if seed >= first + sessions || failures.lock().unwrap().len() >= most {
                        break;
                    }
                    let steps = script(seed, undone());
                    let Err(whole) = play(mode, &steps, &root, &ctx, true, false) else {
                        continue;
                    };
                    let steps = if std::env::var("QUEUE_SIM_SHRINK").is_ok_and(|on| on == "0") {
                        steps
                    } else {
                        shrink(mode, steps, &root, &ctx)
                    };
                    let (error, log) = play(mode, &steps, &root, &ctx, true, false)
                        .err()
                        .unwrap_or(whole);
                    failures.lock().unwrap().push((seed, steps, error, log));
                }
                let _ = std::fs::remove_dir_all(&root);
            });
        }
    });
    let mut failures = failures.into_inner().unwrap();
    failures.sort_by_key(|(_, steps, _, _)| steps.len());
    let report: Vec<String> = failures
        .iter()
        .map(|(seed, steps, error, log)| {
            let steps: Vec<String> = steps
                .iter()
                .map(|step| format!("  {:?}, then {} ms", step.act, step.then))
                .collect();
            format!(
                "\n{name} session, seed {seed}: {error}\nsteps:\n{}\nlog:\n{}",
                steps.join("\n"),
                log.join("\n")
            )
        })
        .collect();
    assert!(report.is_empty(), "{}", report.join("\n"));
}

#[test]
fn the_built_in_player_keeps_every_promise_about_the_queue() {
    listen(Mode::BuiltIn, "built-in");
}

#[test]
fn soloist_keeps_every_promise_about_the_queue() {
    listen(Mode::Soloist, "soloist");
}

#[test]
fn the_mixed_queue_keeps_every_promise_about_the_queue() {
    listen(Mode::Mixed, "mixed");
}

/// Plays the first `steps` steps of a random session, which once failed.
fn replay(mode: Mode, seed: u64, steps: usize) {
    let script = script(seed, false);
    let root = std::env::temp_dir().join(format!(
        "spotifast-queue-sim-replay-{mode:?}-{seed}-{}",
        std::process::id()
    ));
    let outcome = play(
        mode,
        &script[..steps],
        &root,
        &egui::Context::default(),
        true,
        false,
    );
    let _ = std::fs::remove_dir_all(&root);
    if let Err((error, log)) = outcome {
        panic!("{mode:?}, seed {seed}: {error}\nlog:\n{}", log.join("\n"));
    }
}

/// Replays the first `steps` of a seed's session with the never-undone
/// checks on, whatever `QUEUE_SIM_UNDONE` says.
fn replay_undone(mode: Mode, seed: u64, steps: usize) {
    let script = script(seed, true);
    let root = std::env::temp_dir().join(format!(
        "spotifast-queue-sim-undone-{mode:?}-{seed}-{}",
        std::process::id()
    ));
    let ctx = egui::Context::default();
    // Simulated time only, as every session runs.
    crate::clock::stop();
    let mut session = Session::new(mode, &root, &ctx);
    session.log = Some(Vec::new());
    session.undone = true;
    let outcome = session.run(&script[..steps]);
    session.app.backend.shutdown();
    let log = session.log.take().unwrap_or_default();
    drop(session);
    let _ = std::fs::remove_dir_all(&root);
    if let Err(error) = outcome {
        panic!("{mode:?}, seed {seed}: {error}\nlog:\n{}", log.join("\n"));
    }
}

/// Soloist's state reads say nothing plays while a queue read names the
/// started song as playing: the song stays shown, and its playlist with it.
#[test]
fn a_queue_read_naming_the_started_song_keeps_its_playlist_on_soloist() {
    replay_undone(Mode::Soloist, 282, 3);
}

/// Spotify's state reads still name the song before a start, and the reads
/// that would name the start are lost, past the time a start is shown
/// unconfirmed. Queue reads named the started song meanwhile, so it stays.
#[test]
fn a_started_song_named_by_queue_reads_outlasts_lagging_states_on_soloist() {
    replay_undone(Mode::Soloist, 20978, 2);
}

/// And the playlist it plays from stays with it, though a lagging state
/// still names the album played before.
#[test]
fn a_started_song_named_by_queue_reads_keeps_its_playlist_over_lagging_states() {
    replay_undone(Mode::Soloist, 89315, 3);
}

/// The same in a mixed playlist.
#[test]
fn a_started_song_named_by_queue_reads_outlasts_lagging_states_in_a_mixed_playlist() {
    replay_undone(Mode::Mixed, 567, 9);
}

/// Three quick starts on this computer's player choose a song again while
/// the second still loads. The engine names the song from before as it
/// loads, which is no arrival, so the second song's late start stays away.
#[test]
fn a_song_chosen_again_waits_for_its_own_load_on_the_built_in_player() {
    replay_undone(Mode::BuiltIn, 2907, 3);
}

/// A song ends as a later copy of the next queued song is clicked, while
/// the songs are still being added. The earlier copy started by itself,
/// so the jump has not come true and still goes out.
#[test]
fn an_earlier_copy_starting_is_not_the_clicked_one() {
    replay(Mode::Soloist, 41947, 5);
}

/// Next and Previous wait behind songs being added, and Spotify names the
/// song an earlier Next started only after they are answered. That is the
/// same play, and the copy of it still queued stays in line.
#[test]
fn a_song_a_skip_started_named_late_leaves_its_queued_copy() {
    replay(Mode::Soloist, 6847, 6);
}

/// Spotify holds back a song added under a rate limit, and Next leaves
/// before it, past it. The song lands later, ahead of one added since: it
/// still waits, and the list names it once, not twice.
#[test]
fn a_held_back_song_a_next_went_past_waits_ahead_of_later_ones() {
    replay(Mode::Soloist, 6183, 15);
}

/// A song ends as Next goes to this computer's player, and Next then
/// starts a queued copy of the song that played before. That is a new play
/// of the copy, not a late word of the old one.
#[test]
fn a_queued_copy_of_the_song_a_next_passed_leaves_when_it_plays() {
    replay(Mode::BuiltIn, 33785, 7);
}

/// A song ends as a jump to a later queued row goes to this computer's
/// player. The player takes a row the jump removes and plays it, the
/// removal misses, and a later copy of that song still waits.
#[test]
fn a_row_a_jump_removes_that_plays_as_a_song_ends_takes_no_other() {
    replay(Mode::BuiltIn, 51310, 10);
    replay(Mode::BuiltIn, 30527, 20);
}

/// A song ends as another start goes to this computer's player. The player
/// takes the next queued song to load it, and the start replaces it before
/// it plays: that song has left the queue all the same.
#[test]
fn a_queued_song_loaded_as_a_start_lands_leaves_the_queue() {
    replay(Mode::BuiltIn, 29176, 6);
}

/// Next sends this computer's player to the next queued song, whose row
/// the app takes at once, and a start lands as it loads. That song is gone
/// with its row already: a later copy of it stays queued. Nor does the
/// player's next song, which it loads in place of one a song's end took,
/// take a row.
#[test]
fn a_skip_replaced_as_it_loads_takes_no_other_row() {
    replay(Mode::BuiltIn, 13387, 21);
    replay(Mode::BuiltIn, 1604, 7);
}

/// A click on the queue's first row, a copy of the playing song, sends
/// Next to this computer's player, and the app takes the row at once.
/// When the copy plays, it takes no other row.
#[test]
fn a_queued_copy_a_skip_chose_takes_no_other_row_when_it_plays() {
    replay(Mode::BuiltIn, 3223, 5);
}

/// A song ends as a jump goes to this computer's player, which loads a row
/// the jump removes. A copy of that song queued after the jump has not
/// reached the player yet, and still waits.
#[test]
fn a_row_a_jump_removes_that_loads_as_a_song_ends_leaves_a_later_copy_waiting() {
    replay(Mode::BuiltIn, 76475, 19);
}

/// Play next while the songs saved at close still wait to come back. They
/// become songs queued here, behind the new one, and reach the player in
/// that order.
#[test]
fn play_next_puts_the_saved_songs_behind_the_new_one() {
    replay(Mode::BuiltIn, 22956, 14);
}

/// Previous pressed while a play from the top of a playlist was still on
/// its way: nothing comes before that song, so it starts again and stays
/// shown, rather than the song from before the play coming back.
#[test]
fn previous_right_after_a_start_keeps_the_started_song() {
    replay(Mode::Soloist, 42247, 18);
}

/// Previous on an album whose songs the app has not loaded, so it cannot
/// name the song before, then a song queued and the song's end. A queue
/// read from after Previous names where it went, and the queued copy that
/// follows is taken as the one that started.
#[test]
fn a_song_queued_after_previous_to_an_unknown_song_starts() {
    replay(Mode::Soloist, 36095, 4);
}

/// Next pressed with no list loaded, so the app could not name the song
/// it goes to, then a copy of the started song queued and the song's end.
/// The start's own song must not stand in for that copy.
#[test]
fn next_to_an_unknown_song_lets_a_queued_copy_of_the_start_play() {
    replay(Mode::Soloist, 37745, 11);
}

/// Two Nexts held behind songs being added go out before Spotify has them,
/// and the playlist's only song starts again. Once the songs are added, the
/// queue read that still lists them first puts them back at once, rather
/// than leaving one shown as playing and listed again below it.
#[test]
fn skips_that_ran_before_their_songs_were_added_give_them_back() {
    replay(Mode::Soloist, 12514, 7);
}

/// A Next is refused after a start sent later was already answered: the
/// start's song stays, and the song from before does not come back.
#[test]
fn a_refused_next_answered_after_a_later_start_keeps_the_start() {
    replay_undone(Mode::Soloist, 1890, 17);
}

/// Two Nexts wait on Spotify while a queue read names the song Previous
/// went back to. The skips that left before their songs were added are
/// not yet taken back: the Nexts still on their way lead on from there.
#[test]
fn skips_still_unanswered_keep_the_songs_they_passed() {
    replay(Mode::Soloist, 91930, 16);
}

/// A Next held behind songs being added goes out after the song it led to
/// played by itself, and lands on the song queued after it. That song
/// playing tells the skip's song played out: it is not queued again.
#[test]
fn a_skip_landing_on_the_next_queued_song_gives_nothing_back() {
    replay(Mode::Mixed, 74890, 12);
}

/// Previous on a song whose list is unknown, and the song ends at once. A
/// queue read names the song that followed; a state asked before that read
/// and answered after it does not take the old song back.
#[test]
fn a_state_asked_before_previous_landed_is_older_than_the_landing() {
    replay(Mode::Soloist, 40365, 29);
}

/// Next to a queued song, then Next again with nothing known after it. Once
/// Spotify answers, the queued song counts as played, not as a song still
/// to come.
#[test]
fn next_on_from_a_queued_song_leaves_it_played() {
    replay(Mode::Soloist, 59283, 17);
}

/// Next to a queued copy of the song playing, refused by the phone. A state
/// naming that song before the refusal speaks of the copy before, so the
/// refused Next still gives its row back.
#[test]
fn a_refused_next_to_a_copy_of_the_song_playing_gives_its_row_back() {
    replay(Mode::Soloist, 89505, 23);
}

/// Previous goes back from a queued song to one the app cannot name, and a
/// queue read says where. A player state asked after that read still tells
/// of the moment before Previous: the song left is no new play, and a copy
/// of it queued since still waits.
#[test]
fn a_state_from_before_previous_after_its_landing_takes_no_queued_copy() {
    replay(Mode::Soloist, 87723, 9);
    replay(Mode::Soloist, 33998, 9);
}

/// A click three rows down, past a song Spotify holds back under a rate
/// limit, sends its skips once they have waited, and Spotify answers them
/// before it takes the song. The playlist repeats the song playing, so the
/// skips' song is named only after the song has landed: it still came too
/// late for them, and goes back on top.
#[test]
fn a_song_landing_after_the_skips_were_answered_waits_on_top() {
    replay(Mode::Soloist, 71943, 31);
}

/// Next leaves a fresh start on the phone for a song the app cannot name,
/// and Spotify takes long to answer it. A queue read the app accepts
/// meanwhile names the song Next went to and the rows below it, and a click
/// on one of them steps down from that song at once.
#[test]
fn a_click_while_a_next_from_a_start_waits_takes_its_rows_at_once() {
    replay(Mode::Soloist, 4368, 16);
}

/// Opened again with a saved queue, playback moved to a phone, a song
/// queued there, and a row of the saved playlist clicked before the phone
/// answered the addition. The phone keeps its queue when the playlist
/// starts, so the song stays on top of Playing next.
#[test]
fn a_saved_row_clicked_on_a_phone_keeps_the_song_queued_there() {
    replay(Mode::Soloist, 38748, 16);
}

/// The same on a phone, but the row clicked is the queued song itself: it
/// plays, so it leaves Playing next, whatever the phone keeps.
#[test]
fn a_queued_row_clicked_on_a_phone_leaves_playing_next() {
    replay(Mode::Soloist, 37779, 13);
}

/// A click on a later copy of the playing song, past a local file still
/// being added to the mixed queue, as an earlier copy started by itself.
/// The file lands ahead of the rows after that copy, so the jump has not
/// come true and still goes out.
#[test]
fn a_jump_past_a_song_still_being_added_goes_out_after_an_earlier_copy_starts() {
    replay(Mode::Mixed, 12580, 22);
}

/// Opened again with a saved queue, playback moved to a phone, and Play
/// pressed before the phone said anything. Its first report, paused,
/// leaves the saved queue on show, as it does when it comes before Play.
#[test]
fn a_paused_report_after_play_keeps_the_saved_queue() {
    replay(Mode::Soloist, 48393, 8);
}

/// A song ends just as this computer's player is told to rebuild its
/// queue. The old queue's head starts, and the rebuild puts it back; the
/// app rebuilds once more after the start, so no copy is left over.
#[test]
fn a_song_ending_during_a_queue_rebuild_leaves_no_copy_behind() {
    replay(Mode::BuiltIn, 5226, 12);
}

/// With one playlist row on show, Shuffle changes no order the app can
/// compare, and a song is queued that the reshuffled playlist also holds.
/// The playlist's new rows ahead of it are not songs queued elsewhere.
#[test]
fn a_shuffle_of_one_row_on_show_still_deals_new_rows() {
    replay(Mode::BuiltIn, 42949, 6);
}

/// A song is queued while the same song shows as playing, before Spotify
/// has named what plays. Its report then is of that play: the queued copy
/// still waits.
#[test]
fn a_song_queued_behind_itself_waits_for_its_turn_on_soloist() {
    replay(Mode::Soloist, 60015, 4);
}

/// A queue row is clicked and Next pressed before the jump is answered.
/// Next starts its song first, then the player refuses the jump: the rows
/// the jump took come back, less the one Next played.
#[test]
fn a_refused_jump_gives_its_rows_back_after_a_next_started_its_song() {
    replay(Mode::Soloist, 47829, 6);
}

/// Shuffle goes off, and an answer shows the new order before Spotify says
/// it is done. Its word deals nothing new, so songs queued later behind
/// another app's song are still found behind it.
#[test]
fn a_late_word_of_a_shuffle_already_seen_deals_nothing_new() {
    replay(Mode::Soloist, 25608, 12);
}

/// Shuffle is on when a song of another playlist starts. Spotify answers
/// late, with the moment before the play and with the Shuffle it remembers
/// for the account, which is off. Seen once as Shuffle going off by itself
/// two seconds later, with Next up down to the playlist's last rows.
fn shuffle_survives_a_start_in_another_playlist(mode: Mode) {
    let step = |act, then, luck| Step { act, then, luck };
    // A plain playlist, then the album, or with local files the mixed one.
    let (first, other) = if mode == Mode::Mixed { (5, 0) } else { (0, 3) };
    let script = [
        step(Act::Start(first, 0), 800, 11),
        step(Act::ToggleShuffle, 9_000, 12),
        step(Act::Start(other, 1), 2_000, 13),
        step(Act::Wait, 6_000, 14),
        step(Act::ShufflePlay(0), 9_000, 15),
        step(Act::Start(3, 2), 2_000, 16),
        step(Act::Next, 6_000, 17),
    ];
    let root = std::env::temp_dir().join(format!(
        "spotifast-queue-sim-clip-{mode:?}-{}",
        std::process::id()
    ));
    let outcome = play(mode, &script, &root, &egui::Context::default(), true, true);
    let _ = std::fs::remove_dir_all(&root);
    if let Err((error, log)) = outcome {
        panic!("{mode:?}: {error}\nlog:\n{}", log.join("\n"));
    }
}

/// A mixed playlist started from its header, which opens with a local
/// file, shows that file playing at once rather than no song until
/// Soloist answers, so a report from before can't show the old song.
#[test]
fn a_mixed_playlist_started_from_its_header_shows_its_local_file_at_once() {
    let root =
        std::env::temp_dir().join(format!("spotifast-queue-sim-header-{}", std::process::id()));
    let ctx = egui::Context::default();
    crate::clock::stop();
    let mut session = Session::new(Mode::Mixed, &root, &ctx);
    session.act(Act::StartHeader(0)).expect("the start");
    let shown = session.app.current_track_uri();
    session.app.backend.shutdown();
    drop(session);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(shown.as_deref(), Some(LOCAL_ONE));
}

#[test]
fn shuffle_survives_a_start_in_another_playlist_on_the_built_in_player() {
    shuffle_survives_a_start_in_another_playlist(Mode::BuiltIn);
}

#[test]
fn shuffle_survives_a_start_in_another_playlist_on_soloist() {
    shuffle_survives_a_start_in_another_playlist(Mode::Soloist);
}

#[test]
fn shuffle_survives_a_start_in_another_playlist_on_the_mixed_queue() {
    shuffle_survives_a_start_in_another_playlist(Mode::Mixed);
}
