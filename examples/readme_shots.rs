//! Draws one picture of the app for the README, with nothing but invented
//! names in it.
//!
//! `python contrib/perscribe/readme/capture.py` runs this once per picture,
//! on a desktop nobody sees, after filling the profile folder with the covers
//! and songs it names. It starts from the demo's offline app and replaces the
//! playlists, songs, queue and Local files page the pictures show.

#[cfg(feature = "demo")]
fn main() -> eframe::Result {
    shots::main()
}

#[cfg(not(feature = "demo"))]
fn main() {
    eprintln!("build this example with --features demo");
}

#[cfg(feature = "demo")]
mod shots {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use eframe::egui;
    use spotifast::api::models::{
        Album, ArtistRef, Image, Owner, PlayableItem, Playlist, PlaylistItem, Queue, Track,
        TrackCount,
    };
    use spotifast::app::{App, AppOptions};
    use spotifast::model::{Loadable, Page, TableItem};
    use spotifast::player::{LocalTrack, Playback};
    use spotifast::settings::{Settings, ThemeChoice};

    /// The invented songs on Spotify: title, artist, album, seconds, cover.
    const SONGS: &[(&str, &str, &str, u32, u32)] = &[
        ("Harbour Lights", "Mira Solace", "Slow Weather", 214, 0),
        ("Paper Boats", "The Quiet Hours", "Northbound", 187, 1),
        ("Second Summer", "Junia Park", "Second Summer", 243, 2),
        ("Overnight Train", "Kites & Wires", "Signals", 268, 3),
        ("Warm Static", "Kites & Wires", "Signals", 199, 3),
        ("Low Tide", "Mira Solace", "Slow Weather", 305, 0),
        ("Lantern Street", "Olin Reyes", "Corner Shop", 176, 4),
        ("Glass Garden", "Junia Park", "Second Summer", 231, 2),
        ("Half Awake", "Velvet Atlas", "Cartography", 222, 5),
        ("Long Way Round", "The Quiet Hours", "Northbound", 254, 1),
        ("Copper Sky", "Olin Reyes", "Corner Shop", 208, 4),
        ("Meridian", "Velvet Atlas", "Cartography", 317, 5),
    ];

    /// Invented songs with Japanese names, for the romaji filter: title,
    /// artist, album, seconds, cover.
    const JAPANESE: &[(&str, &str, &str, u32, u32)] = &[
        ("光の街", "青葉ソラ", "光の街", 229, 2),
        ("夜の港", "月島ひかり", "港町", 251, 0),
        ("風の音", "月島ひかり", "港町", 198, 0),
        ("ひかりのうた", "青葉ソラ", "光の街", 212, 2),
        ("雨上がり", "小川レン", "四季", 236, 4),
    ];

    /// Playlists in the library: name, songs, cover.
    const PLAYLISTS: &[(&str, u32, u32)] = &[
        ("Evening mix", 14, 20),
        ("Road trip", 86, 21),
        ("Kitchen radio", 41, 22),
        ("Deep work", 120, 23),
        ("Sunday morning", 33, 24),
        ("Rehearsal tapes", 18, 25),
        ("Running", 57, 26),
        ("Dinner party", 64, 27),
        ("Old favourites", 203, 28),
    ];

    fn images(cover: u32) -> Vec<Image> {
        // Never fetched: capture.py puts these in the art cache.
        [640, 300, 64]
            .map(|size| Image {
                url: format!("https://covers.invalid/{cover}/{size}"),
                width: Some(size),
                height: Some(size),
            })
            .to_vec()
    }

    fn song(index: usize) -> Track {
        let (title, artist, album, seconds, cover) = SONGS[index];
        Track {
            id: Some(format!("song{index}")),
            uri: format!("spotify:track:song{index}"),
            name: title.into(),
            duration_ms: seconds * 1000,
            artists: vec![ArtistRef {
                name: artist.into(),
                ..ArtistRef::default()
            }],
            album: Some(Album {
                id: format!("album{cover}"),
                name: album.into(),
                images: images(cover),
                ..Album::default()
            }),
            ..Track::default()
        }
    }

    /// The local songs, from the list capture.py wrote beside the files:
    /// title, artist, album and seconds, separated by tabs.
    fn local_songs(folder: &Path) -> Vec<(Track, PathBuf)> {
        let list = std::fs::read_to_string(folder.join("songs.tsv")).expect("the song list");
        list.lines()
            .map(|line| {
                let parts: Vec<&str> = line.split('\t').collect();
                let [title, artist, album, seconds] = parts[..] else {
                    panic!("not a song: {line}");
                };
                let plus = |text: &str| text.replace(' ', "+");
                let uri = format!(
                    "spotify:local:{}:{}:{}:{seconds}",
                    plus(artist),
                    plus(album),
                    plus(title)
                );
                let track = Track {
                    uri,
                    name: title.into(),
                    duration_ms: seconds.parse::<u32>().expect("seconds") * 1000,
                    is_local: true,
                    artists: vec![ArtistRef {
                        name: artist.into(),
                        ..ArtistRef::default()
                    }],
                    album: Some(Album {
                        name: album.into(),
                        ..Album::default()
                    }),
                    ..Track::default()
                };
                (track, folder.join(format!("{title}.mp3")))
            })
            .collect()
    }

    fn playlist(index: usize) -> Playlist {
        let (name, songs, cover) = PLAYLISTS[index];
        Playlist {
            id: format!("pl{index}"),
            name: name.into(),
            uri: format!("spotify:playlist:pl{index}"),
            images: images(cover),
            owner: Owner {
                id: Some("demo".into()),
                display_name: Some("Robin".into()),
                uri: None,
            },
            tracks: Some(TrackCount { total: songs }),
            ..Playlist::default()
        }
    }

    fn fill(app: &mut App, music: &Path) {
        let locals = local_songs(music);
        let local = |title: &str| {
            let found = locals.iter().find(|(track, _)| track.name == title);
            found.expect("a listed song").0.clone()
        };

        if let Some(user) = &mut app.user {
            user.display_name = Some("Robin".into());
            user.images = images(40);
        }
        app.user_images
            .insert("demo".into(), Some(images(40)[2].url.clone()));
        app.search.query.clear();
        app.search.committed.clear();
        app.recents = Default::default();

        // The folder, as a scan of it would report.
        app.settings.local_files_folder = Some(music.to_string_lossy().into_owned());
        let rows: Vec<TableItem> = locals
            .iter()
            .map(|(track, _)| (PlayableItem::Track(track.clone()), None, None))
            .collect();
        let files: HashMap<_, _> = locals
            .iter()
            .map(|(track, path)| (track.uri.clone(), path.clone()))
            .collect();
        app.local_file_rows = Arc::new(rows);
        app.local_files = Some((music.to_path_buf(), Arc::new(files)));
        app.local_files_revision += 1;
        app.local_files_scanning = false;

        // The library, and a playlist that mixes both kinds of songs.
        let playlists: Vec<Playlist> = (0..PLAYLISTS.len()).map(playlist).collect();
        for playlist in &playlists {
            app.saved.insert(playlist.uri.clone(), true);
        }
        let mixed: Vec<Track> = vec![
            song(0),
            local("Attic Window"),
            song(1),
            song(2),
            local("Last Tram"),
            song(3),
            song(5),
            local("Coastal Bus"),
            song(6),
            song(7),
            song(8),
            song(9),
            song(10),
            song(11),
        ];
        for (index, track) in mixed.iter().enumerate() {
            app.saved.insert(track.uri.clone(), index % 4 != 3);
        }
        let mut page = app.playlist_pages.remove("pl1").unwrap_or_default();
        page.contributors.clear();
        page.playlist = Loadable::Loaded(playlists[0].clone());
        page.items.items = mixed
            .iter()
            .enumerate()
            .map(|(index, track)| PlaylistItem {
                added_at: Some(format!("2026-11-{:02}T18:00:00Z", 28 - index)),
                is_local: track.is_local,
                added_by: None,
                item: Some(PlayableItem::Track(track.clone())),
                track: None,
            })
            .collect();
        page.items.total = Some(mixed.len() as u32);
        page.items.revision += 1;
        app.playlist_pages.clear();
        app.playlist_pages.insert("pl0".into(), page);
        // What the others hold, for the checks in the Save in list.
        for (index, playlist) in playlists.iter().enumerate().skip(1) {
            let held = if index == 4 { song(0) } else { song(4) };
            let page = app.playlist_pages.entry(playlist.id.clone()).or_default();
            page.playlist = Loadable::Loaded(playlist.clone());
            page.items.items = vec![PlaylistItem {
                item: Some(PlayableItem::Track(held)),
                ..PlaylistItem::default()
            }];
            page.items.total = Some(1);
            page.items.loaded_once = true;
        }
        app.library.playlists = Loadable::Loaded(playlists);

        // The first song is playing here, and the rest follow.
        let now = &mixed[0];
        app.queue = Loadable::Loaded(Queue {
            currently_playing: Some(PlayableItem::Track(now.clone())),
            queue: mixed[1..]
                .iter()
                .cloned()
                .map(PlayableItem::Track)
                .collect(),
        });
        app.manual_queue.clear();
        if let Some(remote) = &mut app.remote {
            remote.state.item = Some(PlayableItem::Track(now.clone()));
            remote.state.shuffle_state = false;
            if let Some(context) = &mut remote.state.context {
                context.uri = "spotify:playlist:pl0".into();
            }
        }
        let art = images(SONGS[0].4);
        app.local_ready = true;
        app.local.track = Some(LocalTrack {
            uri: now.uri.clone(),
            title: now.name.clone(),
            artists: now.artists.clone(),
            album: SONGS[0].2.into(),
            art_url: Some(art[0].url.clone()),
            art_small_url: Some(art[2].url.clone()),
            duration_ms: now.duration_ms,
            is_episode: false,
        });
        app.local.position_ms = 61_000;
        app.local.playback = Playback::Playing;
    }

    /// The playlist with songs of Japanese names added, filtered by a word
    /// in romaji that finds them in kanji, kana and their artists.
    fn romaji(app: &mut App) {
        let page = app
            .playlist_pages
            .get_mut("pl0")
            .expect("the mixed playlist");
        for (index, &(title, artist, album, seconds, cover)) in JAPANESE.iter().enumerate() {
            let track = Track {
                id: Some(format!("japanese{index}")),
                uri: format!("spotify:track:japanese{index}"),
                name: title.into(),
                duration_ms: seconds * 1000,
                artists: vec![ArtistRef {
                    name: artist.into(),
                    ..ArtistRef::default()
                }],
                album: Some(Album {
                    id: format!("album{cover}"),
                    name: album.into(),
                    images: images(cover),
                    ..Album::default()
                }),
                ..Track::default()
            };
            app.saved.insert(track.uri.clone(), true);
            page.items.items.push(PlaylistItem {
                added_at: Some(format!("2026-12-{:02}T18:00:00Z", 10 + index)),
                is_local: false,
                added_by: None,
                item: Some(PlayableItem::Track(track)),
                track: None,
            });
        }
        page.items.total = Some(page.items.items.len() as u32);
        page.items.revision += 1;
        page.filter = "hikari".into();
    }

    /// The Now Playing panel open on the playing song, with invented words
    /// to follow; or on the local song `local`, played from its file, whose
    /// cover comes from the file and which has no words.
    fn now_playing(app: &mut App, local: Option<&str>) {
        app.show_queue_panel = false;
        app.show_now_playing_panel = true;
        let mut lyrics = None;
        if let Some(title) = local {
            let row = app
                .local_file_rows
                .iter()
                .find_map(|(item, _, _)| match item {
                    PlayableItem::Track(track) if track.name == title => Some(track.clone()),
                    _ => None,
                });
            let track = row.expect("a listed local song");
            app.local.track = Some(LocalTrack {
                uri: track.uri.clone(),
                title: track.name.clone(),
                artists: track.artists.clone(),
                album: track
                    .album
                    .as_ref()
                    .map(|album| album.name.clone())
                    .unwrap_or_default(),
                art_url: None,
                art_small_url: None,
                duration_ms: track.duration_ms,
                is_episode: false,
            });
            app.local.position_ms = 42_000;
            if let Some(remote) = &mut app.remote {
                remote.state.item = Some(PlayableItem::Track(track.clone()));
            }
            if let Loadable::Loaded(queue) = &mut app.queue {
                queue.currently_playing = Some(PlayableItem::Track(track));
            }
        } else {
            let lines = [
                "Harbour lights are coming on",
                "One by one along the quay",
                "Every boat that's out tonight",
                "Has a window left for me",
                "Slow weather on the water",
                "Rain that doesn't want to fall",
                "I could wait here till the morning",
                "I could wait here after all",
                "Ropes are singing on the mooring",
                "Gulls asleep along the wall",
            ];
            lyrics = Some(spotifast::lyrics::Lyrics {
                lines: lines
                    .iter()
                    .enumerate()
                    .map(|(index, text)| spotifast::lyrics::Line {
                        at_ms: Some(48_000 + 6_000 * index as u32),
                        text: (*text).to_string(),
                        ..Default::default()
                    })
                    .collect(),
                synced: true,
                instrumental: false,
            });
        }
        app.lyrics_uri = app.now_playing().map(|now| now.uri);
        app.lyrics = Loadable::Loaded(lyrics);
        // Spotify's credits for a Spotify song; a local file has only its
        // tags.
        if let Some(now) = app.now_playing().filter(|_| local.is_none()) {
            let credits = spotifast::demo::sample_credits(&now);
            app.credits.insert(now.uri, Loadable::Loaded(Some(credits)));
        }
    }

    /// The pointer a picture asks for, moved by this and not by the mouse.
    enum Pointer {
        Click(egui::Pos2),
        Drag(egui::Pos2, egui::Pos2),
    }

    impl Pointer {
        fn parse(text: &str) -> Self {
            let point = |text: &str| {
                let (x, y) = text.split_once(',').expect("X,Y");
                egui::pos2(x.parse().expect("X"), y.parse().expect("Y"))
            };
            match text.split_once(':') {
                Some((from, to)) => Self::Drag(point(from), point(to)),
                None => Self::Click(point(text)),
            }
        }

        /// The events of one frame, counted from when the page has settled.
        fn events(&self, frame: u32) -> Vec<egui::Event> {
            let (from, to) = match self {
                Self::Click(at) => (*at, *at),
                Self::Drag(from, to) => (*from, *to),
            };
            // Resting first lets the app lay out what lies under the pointer.
            const REST: u32 = 20;
            let gone = (frame.saturating_sub(REST + 1) as f32 / 20.0).min(1.0);
            let pos = from.lerp(to, gone);
            let mut events = vec![egui::Event::PointerMoved(pos)];
            let released = matches!(self, Self::Click(_)) && frame == REST + 1;
            if frame == REST || released {
                events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: frame == REST,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            events
        }
    }

    struct Shot {
        app: App,
        out: PathBuf,
        pointer: Option<Pointer>,
        pointer_frame: u32,
        settled: Instant,
        due: Instant,
        asked: bool,
    }

    impl eframe::App for Shot {
        fn persist_egui_memory(&self) -> bool {
            false
        }

        fn raw_input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
            // Nobody sees this window, so it never has the focus the app
            // expects of one being used.
            input.focused = true;
            if let Some(viewport) = input.viewports.get_mut(&input.viewport_id) {
                viewport.focused = Some(true);
            }
            input.events.retain(|event| {
                !matches!(
                    event,
                    egui::Event::WindowFocused(_)
                        | egui::Event::PointerMoved(_)
                        | egui::Event::PointerButton { .. }
                        | egui::Event::PointerGone
                )
            });
            if Instant::now() >= self.settled
                && let Some(pointer) = &self.pointer
            {
                input.events.extend(pointer.events(self.pointer_frame));
                self.pointer_frame += 1;
            }
        }

        fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
            self.app.background_frame(ctx);
            ctx.request_repaint();
            if !self.asked && Instant::now() >= self.due {
                self.asked = true;
                let (out, context) = (self.out.clone(), ctx.clone());
                ctx.request_screenshot(move |picture| {
                    let [width, height] = picture.resolution().map(|side| side as u32);
                    let pixels = picture
                        .pixels()
                        .iter()
                        .flat_map(|pixel| pixel.to_array())
                        .collect();
                    image::RgbaImage::from_raw(width, height, pixels)
                        .expect("as many pixels as its size")
                        .save(&out)
                        .expect("the picture is written");
                    context.send_viewport_cmd(egui::ViewportCommand::Close);
                });
            }
        }

        fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
            self.app.frame_ui(ui);
        }
    }

    /// Arguments: profile folder, output PNG, page, theme, extras, width,
    /// height and zoom, milliseconds to wait, and a pointer or `-`.
    pub fn main() -> eframe::Result {
        let arguments: Vec<String> = std::env::args().skip(1).collect();
        let [
            profile,
            out,
            page,
            theme,
            extras,
            width,
            height,
            zoom,
            wait,
            pointer,
        ] = &arguments[..]
        else {
            eprintln!("run contrib/perscribe/readme/capture.py instead");
            std::process::exit(2);
        };
        let number = |text: &String| text.parse::<f32>().expect("a number");
        let profile = PathBuf::from(profile);
        let dirs = spotifast::paths::AppDirs {
            config: profile.join("config"),
            state: profile.join("state"),
            cache: profile.join("cache"),
        };
        dirs.ensure().expect("the profile folder");
        let settings = Settings {
            theme: match theme.as_str() {
                "light" => ThemeChoice::Light,
                _ => ThemeChoice::Dark,
            },
            zoom: number(zoom),
            winamp_window: false,
            ..Settings::default()
        };
        // Nothing of the real computer: no sign-in, tray or media keys.
        let options = AppOptions {
            restore_sign_in: false,
            media_controls: false,
            tray: false,
            autostart: false,
        };
        let waker = spotifast::backend::Waker::default();
        let mut app = App::new(&waker, dirs, settings, options);
        spotifast::demo::populate(&mut app);
        fill(&mut app, &profile.join("Music"));
        app.show_queue_panel = extras.split(',').any(|extra| extra == "queue");
        for extra in extras.split(',') {
            match extra {
                "now-playing" => now_playing(&mut app, None),
                "now-playing-local" => now_playing(&mut app, Some("Attic Window")),
                "romaji" => romaji(&mut app),
                _ => {}
            }
        }
        app.open(Page::decode(page).expect("a page"));

        spotifast::window::set_fixed_size(true);
        let size = [number(width) * number(zoom), number(height) * number(zoom)];
        let native = eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_title("Spotifast")
                .with_decorations(false)
                .with_active(false)
                .with_inner_size(size)
                .with_min_inner_size(size)
                .with_max_inner_size(size),
            persist_window: false,
            persistence_path: Some(profile.join("window.ron")),
            ..Default::default()
        };
        let out = PathBuf::from(out);
        let pointer = (pointer != "-").then(|| Pointer::parse(pointer));
        let wait = Duration::from_millis(number(wait) as u64);
        eframe::run_native(
            "Spotifast",
            native,
            Box::new(move |cc| {
                app.attach(&cc.egui_ctx);
                // Counted from the first frame, however long starting took.
                let start = Instant::now();
                Ok(Box::new(Shot {
                    app,
                    out,
                    pointer,
                    pointer_frame: 0,
                    settled: start + wait / 2,
                    due: start + wait,
                    asked: false,
                }))
            }),
        )
    }
}
