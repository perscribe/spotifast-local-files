//! The playing song, large, in the right panel: its cover, title and
//! artists, a preview of the words that follows the song, and who made it.
//! Spotify's Now Playing view; it takes the Queue's place, as the Lyrics
//! and Listening activity panels do.

use egui::{Align, CornerRadius, Frame, Id, Layout, Margin, Rect, Sense, UiBuilder, vec2};

use crate::api::models::ArtistRef;
use crate::app::{App, NowPlaying};
use crate::i18n::{gettext, pgettext};
use crate::model::{Action, Loadable, Page};
use crate::player::RepeatMode;
use crate::theme::{self, Icon, Palette};

use super::widgets;

/// Whether the player bar offers the view. The owner approved its look for
/// 1.1.3.
pub(crate) const OFFERED: bool = true;

/// The id of the panel, shown in the root `Ui`.
const PANEL_ID: &str = "now-playing-panel";

/// How tall the lyrics preview is: the line being sung, one before it and a
/// few to come.
pub(crate) const LYRICS_PREVIEW_HEIGHT: f32 = 184.0;

/// The fade over the preview's top and bottom edges, so lines slide in and
/// out of it rather than being cut.
const PREVIEW_FADE: f32 = 18.0;

/// How far the cover, the cards and the heading sit inside the panel's
/// own margin, the same on both sides: on the right it keeps them clear of
/// the scroll bar.
const CONTENT_INSET: f32 = 8.0;

/// Space between the panel's sections.
const SECTION_GAP: f32 = 20.0;

/// The cards' inner margin and corner radius.
const CARD_MARGIN: i8 = 14;
const CARD_RADIUS: u8 = 10;

pub fn side_panel(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    // The same width as the Queue, which it replaces, so switching between
    // the two never moves the page.
    let fit = super::yielding_panel(
        ui,
        PANEL_ID,
        theme::SIDE_PANEL_MIN_WIDTH..=560.0,
        app.settings.queue_width,
        ui.available_width() - super::topbar::least_width(ui.ctx()),
    );
    let panel = egui::Panel::right(PANEL_ID)
        .resizable(true)
        .default_size(app.settings.queue_width)
        .size_range(fit.range.clone())
        .show_separator_line(false)
        .frame(
            Frame::new()
                .fill(palette.panel)
                .inner_margin(Margin::symmetric(12, 12)),
        );
    let response = panel.show(ui, |ui| {
        // The panel sits where the Queue would, under the same controls.
        let window_controls =
            super::window_controls_reservation(ui.ctx(), true, false, ui.available_width());
        ui.add_space(window_controls.queue_top);
        let from = app.playing_from().filter(|_| app.now_playing().is_some());
        let mut close = false;
        let mut open = None;
        egui::Sides::new().shrink_left().show(
            ui,
            |ui| {
                ui.add_space(CONTENT_INSET);
                // Where the song plays from heads the panel, as in Spotify.
                match from {
                    Some(from) => match from.page {
                        Some(page) => {
                            if theme::link(ui, from.name, theme::bold(16.0), palette.text).clicked()
                            {
                                open = Some(page);
                            }
                        }
                        None => {
                            theme::text(ui, from.name, theme::bold(16.0), palette.text);
                        }
                    },
                    None => {
                        theme::text(
                            ui,
                            gettext(locale, "Now playing"),
                            theme::bold(16.0),
                            palette.text,
                        );
                    }
                }
            },
            |ui| {
                close = theme::icon_button(
                    ui,
                    Icon::X,
                    18.0,
                    palette.secondary,
                    palette.text,
                    &gettext(locale, "Close"),
                )
                .clicked();
            },
        );
        if let Some(page) = open {
            app.actions.push(Action::OpenAtPlayingSong(page));
        }
        if close {
            app.actions.push(Action::ToggleNowPlayingPanel);
        }
        ui.add_space(12.0);
        egui::ScrollArea::vertical()
            .id_salt("now-playing-scroll")
            .auto_shrink([false, false])
            // Clear of the scroll bar on the right, and as far in on the
            // left, so the cover and cards sit in the middle of the panel.
            .content_margin(Margin {
                left: CONTENT_INSET as i8,
                right: CONTENT_INSET as i8,
                top: 0,
                bottom: 12,
            })
            .show(ui, |ui| contents(app, ui));
    });
    let width = response.response.rect.width();
    if (width - app.settings.queue_width).abs() > 1.0
        && super::panel_width_chosen(ui, PANEL_ID, &fit)
    {
        app.settings.queue_width = width;
        app.actions.push(Action::SettingsChanged);
    }
}

fn contents(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let Some(now) = app.now_playing() else {
        widgets::empty_state(
            ui,
            &palette,
            Icon::Music,
            &gettext(app.locale, "Nothing playing"),
            &gettext(app.locale, "Pick a song, album, or playlist"),
        );
        return;
    };
    ui.set_min_width(ui.available_width());
    cover(app, ui, &now);
    ui.add_space(16.0);
    heading(app, ui, &now);
    ui.add_space(SECTION_GAP);
    if now.is_episode {
        about_show(app, ui, &now);
    } else {
        lyrics_card(app, ui, &now);
    }
    ui.add_space(SECTION_GAP);
    credits(app, ui, &now);
    if !now.is_episode {
        ui.add_space(SECTION_GAP);
        queue_card(app, ui, &now);
    }
}

/// Below this width the queue card's heading gives Open queue to its foot.
const NARROW_QUEUE_CARD: f32 = 330.0;

/// How many queue rows the card shows before Show all.
pub(crate) const QUEUE_PREVIEW_ROWS: usize = 5;

/// What comes next, as the Queue panel lists it and with its rows' own
/// drag, menus and removal: Playing next, then Next up. Shuffle and Repeat
/// in its heading are the player bar's; Open queue swaps the panel for
/// the Queue. A few rows show, and Show all opens the rest in place.
fn queue_card(app: &mut App, ui: &mut egui::Ui, now: &NowPlaying) {
    let palette = app.palette;
    let locale = app.locale;
    let Loadable::Loaded(queue) = &app.queue else {
        return;
    };
    let total = queue.queue.len();
    let expanded_id = Id::unique("now-playing-queue-expanded");
    let expanded = ui
        .data(|data| data.get_temp::<bool>(expanded_id))
        .unwrap_or(false);
    let title = gettext(locale, "Next in queue");
    // A narrow card keeps its heading whole: Open queue moves to the foot.
    let open_below = ui.available_width() < NARROW_QUEUE_CARD;
    let mut open_queue = false;
    let mut open_queue_below = false;
    let mut shuffle = false;
    let mut repeat = false;
    card_with(
        ui,
        &palette,
        &title,
        |ui| {
            // Right to left: the link last, at the end.
            if !open_below {
                let link = theme::link(
                    ui,
                    gettext(locale, "Open queue"),
                    theme::semibold(13.0),
                    palette.secondary,
                );
                open_queue = link.clicked();
                ui.add_space(6.0);
            }
            let (repeat_icon, repeat_on, repeat_tip) = match now.repeat {
                RepeatMode::Off => (Icon::Repeat, false, gettext(locale, "Repeat")),
                RepeatMode::Context => (Icon::Repeat, true, gettext(locale, "Repeat one")),
                RepeatMode::Track => (Icon::Repeat1, true, gettext(locale, "Repeat off")),
            };
            let button = theme::icon_button(
                ui,
                repeat_icon,
                16.0,
                if repeat_on {
                    palette.accent
                } else {
                    palette.secondary
                },
                if repeat_on {
                    palette.accent_hover
                } else {
                    palette.text
                },
                &repeat_tip,
            );
            repeat = button.clicked();
            let button = theme::icon_button(
                ui,
                Icon::Shuffle,
                16.0,
                if now.shuffle {
                    palette.accent
                } else {
                    palette.secondary
                },
                if now.shuffle {
                    palette.accent_hover
                } else {
                    palette.text
                },
                &gettext(locale, "Shuffle"),
            );
            button.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::Role::CheckBox,
                    true,
                    now.shuffle,
                    gettext(locale, "Shuffle"),
                )
            });
            shuffle = button.clicked();
        },
        |ui| {
            if total == 0 {
                theme::text(
                    ui,
                    gettext(locale, "Nothing next"),
                    theme::regular(13.0),
                    palette.secondary,
                );
                return;
            }
            let limit = (!expanded).then_some(QUEUE_PREVIEW_ROWS);
            super::queue::sections(app, ui, true, limit);
            let more = total > QUEUE_PREVIEW_ROWS;
            if more || open_below {
                ui.add_space(6.0);
                egui::Sides::new().show(
                    ui,
                    |ui| {
                        if !more {
                            return;
                        }
                        let label = if expanded {
                            gettext(locale, "Show less").into_owned()
                        } else {
                            gettext(locale, "Show all ({count})")
                                .replace("{count}", &total.to_string())
                        };
                        if theme::link(ui, label, theme::semibold(13.0), palette.secondary)
                            .clicked()
                        {
                            ui.data_mut(|data| data.insert_temp(expanded_id, !expanded));
                        }
                    },
                    |ui| {
                        if open_below {
                            let link = theme::link(
                                ui,
                                gettext(locale, "Open queue"),
                                theme::semibold(13.0),
                                palette.secondary,
                            );
                            open_queue_below = link.clicked();
                        }
                    },
                );
            }
        },
    );
    if open_queue || open_queue_below {
        app.actions.push(Action::ToggleQueuePanel);
    }
    if shuffle {
        app.actions.push(Action::ToggleShuffle);
    }
    if repeat {
        app.actions.push(Action::CycleRepeat);
    }
}

/// The page the playing thing belongs to: its album, or its podcast.
fn home_page(now: &NowPlaying) -> Option<Page> {
    now.album_id
        .clone()
        .map(Page::Album)
        .or_else(|| now.show_id.clone().map(Page::Show))
}

/// The cover, as wide as the panel. A local file's comes from its tags or
/// its folder, as the player bar's does.
fn cover(app: &mut App, ui: &mut egui::Ui, now: &NowPlaying) {
    let palette = app.palette;
    let side = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    ui.painter().add(
        egui::epaint::Shadow {
            offset: [0, 4],
            blur: 24,
            spread: 0,
            color: egui::Color32::from_black_alpha(if palette.dark { 110 } else { 36 }),
        }
        .as_shape(rect, CornerRadius::same(8)),
    );
    let url = now.art_url.as_deref().or(now.art_small.as_deref());
    widgets::playing_cover(ui, &palette, app.backend.art(), PANEL_ID, url, rect, 8.0);
    let page = home_page(now);
    let response = if page.is_some() {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    };
    if response.clicked()
        && let Some(page) = page
    {
        app.actions.push(Action::OpenAtPlayingSong(page));
    }
}

/// The title, large, and each artist, which opens their page.
fn heading(app: &mut App, ui: &mut egui::Ui, now: &NowPlaying) {
    let palette = app.palette;
    ui.spacing_mut().item_spacing.y = 4.0;
    let title = if home_page(now).is_some() {
        theme::link(ui, &now.title, theme::bold(22.0), palette.text)
    } else {
        theme::text(ui, &now.title, theme::bold(22.0), palette.text)
    };
    if title.clicked()
        && let Some(page) = home_page(now)
    {
        app.actions.push(Action::OpenAtPlayingSong(page));
    }
    ui.horizontal_wrapped(|ui| {
        if now.artists.is_empty() {
            // An episode: its podcast stands where the artists would.
            let show = now.show_id.clone();
            let response = if show.is_some() {
                theme::link(ui, &now.subtitle, theme::regular(14.0), palette.secondary)
            } else {
                theme::text(ui, &now.subtitle, theme::regular(14.0), palette.secondary)
            };
            if response.clicked()
                && let Some(id) = show
            {
                app.actions.push(Action::Open(Page::Show(id)));
            }
        } else {
            widgets::artist_links(
                ui,
                app,
                &now.artists,
                theme::regular(14.0),
                palette.secondary,
            );
        }
    });
}

/// A rounded card on the panel, with a heading.
fn card<R>(
    ui: &mut egui::Ui,
    palette: &Palette,
    title: &str,
    body: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    card_with(ui, palette, title, |_| {}, body)
}

/// A card whose heading has controls at its end, such as Show all.
fn card_with<R>(
    ui: &mut egui::Ui,
    palette: &Palette,
    title: &str,
    header: impl FnOnce(&mut egui::Ui),
    body: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    Frame::new()
        .fill(palette.surface)
        .corner_radius(CornerRadius::same(CARD_RADIUS))
        .inner_margin(Margin::same(CARD_MARGIN))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            egui::Sides::new().shrink_left().show(
                ui,
                |ui| theme::text(ui, title, theme::bold(15.0), palette.text),
                header,
            );
            ui.add_space(6.0);
            body(ui)
        })
}

/// The words around the line being sung, drawn by the Lyrics view itself,
/// in a card that opens the full view when clicked. Without words to
/// follow, the card says what the Lyrics view would, in a line.
fn lyrics_card(app: &mut App, ui: &mut egui::Ui, now: &NowPlaying) {
    let palette = app.palette;
    let locale = app.locale;
    let title = gettext(locale, "Lyrics");
    let words = matches!(&app.lyrics, Loadable::Loaded(Some(lyrics)) if !lyrics.instrumental);
    // A failed fetch offers Retry, which takes its own clicks.
    let failed = matches!(app.lyrics, Loadable::Failed(_));
    let card = card(ui, &palette, &title, |ui| {
        if words {
            lyrics_preview(app, ui, now);
        } else {
            lyrics_state(app, ui);
        }
    });
    if failed {
        return;
    }
    let open = ui
        .interact(
            card.response.rect,
            Id::unique("now-playing-lyrics-card"),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    open.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, &*title));
    if open.clicked() {
        app.actions.push(Action::ToggleLyricsPanel);
    }
}

/// Which song the preview last placed, and the line it placed: the preview
/// follows the song on its own, apart from the Lyrics panel's following.
#[derive(Clone, Default)]
struct PreviewShown {
    uri: String,
    line: Option<Option<usize>>,
}

fn lyrics_preview(app: &mut App, ui: &mut egui::Ui, now: &NowPlaying) {
    let palette = app.palette;
    let (rect, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), LYRICS_PREVIEW_HEIGHT),
        Sense::hover(),
    );
    let mut preview = ui.new_child(
        UiBuilder::new()
            .id_salt("now-playing-lyrics")
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    preview.set_clip_rect(rect.intersect(ui.clip_rect()));
    let id = Id::unique("now-playing-lyrics-shown");
    let held = ui
        .ctx()
        .data(|data| data.get_temp::<PreviewShown>(id))
        .filter(|held| held.uri == now.uri)
        .and_then(|held| held.line);
    // The Lyrics panel's own place in the words stays as it was: opening it
    // from here puts it on the line being sung.
    let panel = (app.lyrics_following, app.lyrics_line_shown);
    app.lyrics_following = true;
    app.lyrics_line_shown = held;
    super::lyrics::preview(app, &mut preview);
    let shown = PreviewShown {
        uri: now.uri.clone(),
        line: app.lyrics_line_shown,
    };
    (app.lyrics_following, app.lyrics_line_shown) = panel;
    ui.ctx().data_mut(|data| data.insert_temp(id, shown));
    // Lines slide in under the card's colour and out again.
    let top = Rect::from_min_size(rect.min, vec2(rect.width(), PREVIEW_FADE));
    let bottom = Rect::from_min_size(
        egui::pos2(rect.left(), rect.bottom() - PREVIEW_FADE),
        vec2(rect.width(), PREVIEW_FADE),
    );
    widgets::paint_vertical_gradient(
        ui,
        top,
        palette.surface,
        palette.surface.gamma_multiply(0.0),
    );
    widgets::paint_vertical_gradient(
        ui,
        bottom,
        palette.surface.gamma_multiply(0.0),
        palette.surface,
    );
}

/// What the Lyrics view shows without words to follow, in one line.
fn lyrics_state(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    let offline = !app.network_reachable;
    let (icon, message) = match &app.lyrics {
        Loadable::NotLoaded | Loadable::Loading if !offline => {
            widgets::loading_row(ui, &palette, locale);
            return;
        }
        Loadable::Failed(error) if !offline => {
            let message = gettext(
                locale,
                // Translators: Keep {error} unchanged. It is the original failure detail.
                "Couldn't fetch the lyrics: {error}",
            )
            .replace("{error}", error);
            wrapped(ui, &message, &palette);
            ui.add_space(8.0);
            if theme::pill_button(ui, &palette, &gettext(locale, "Retry"), false).clicked() {
                app.request_lyrics();
            }
            return;
        }
        Loadable::NotLoaded | Loadable::Loading | Loadable::Failed(_) => {
            (Icon::WifiOff, gettext(locale, "You're offline"))
        }
        Loadable::Loaded(Some(_)) => (Icon::Music, gettext(locale, "Instrumental")),
        Loadable::Loaded(None) => (
            Icon::Mic,
            gettext(locale, "No lyrics found for this track."),
        ),
    };
    ui.horizontal(|ui| {
        theme::icon(ui, icon, 16.0, palette.dim);
        theme::text(ui, message, theme::regular(13.0), palette.secondary);
    });
}

/// Text that wraps to the card's width, in the panel's quiet style.
fn wrapped(ui: &mut egui::Ui, text: &str, palette: &Palette) {
    let galley = crate::bidi::layout(
        ui.painter(),
        text,
        theme::regular(13.0),
        palette.secondary,
        ui.available_width(),
        usize::MAX,
        None,
    );
    ui.add(egui::Label::new(galley));
}

/// An episode has no words to follow; what its podcast says about itself
/// takes their place, when the podcast is known.
fn about_show(app: &mut App, ui: &mut egui::Ui, now: &NowPlaying) {
    let palette = app.palette;
    let Some(show) = now.show_id.as_deref().and_then(|id| app.known_show(id)) else {
        return;
    };
    let name = show.name.clone();
    let description = show.description.trim().to_string();
    if description.is_empty() {
        return;
    }
    card(ui, &palette, &name, |ui| {
        wrapped(ui, &description, &palette)
    });
}

/// One person credited on the playing thing, with what they did.
pub(crate) struct Credit {
    pub(crate) name: String,
    pub(crate) page: Option<Page>,
    pub(crate) role: String,
    /// The artist to follow, for someone with a page.
    pub(crate) artist_uri: Option<String>,
}

/// How many people the card names before Show all.
const CARD_CREDITS: usize = 3;

/// Spotify's full credits for a song, once they have come.
fn full_credits<'a>(app: &'a App, uri: &str) -> Option<&'a crate::credits::Credits> {
    match app.credits.get(uri) {
        Some(Loadable::Loaded(Some(credits))) => Some(credits),
        _ => None,
    }
}

fn person_credit(person: crate::credits::Credited) -> Credit {
    let role = person.parts_line();
    Credit {
        page: person.artist_id.clone().map(Page::Artist),
        artist_uri: person.artist_id.map(|id| format!("spotify:artist:{id}")),
        name: person.name,
        role,
    }
}

/// The credits dialog's sections, under Spotify's headings, from the
/// song's full credits.
pub(crate) fn credit_sections(app: &App, uri: &str) -> Vec<(String, Vec<Credit>)> {
    use crate::credits::Group;
    let locale = app.locale;
    let Some(credits) = full_credits(app, uri) else {
        return Vec::new();
    };
    credits
        .grouped()
        .into_iter()
        .map(|(group, people)| {
            let heading = match group {
                Group::Artist => gettext(locale, "Artist").into_owned(),
                Group::Writing => gettext(locale, "Composition & Lyrics").into_owned(),
                Group::Production => gettext(locale, "Production & Engineering").into_owned(),
                Group::Other(title) => title,
            };
            (heading, people.into_iter().map(person_credit).collect())
        })
        .collect()
}

/// Where the song's credits came from, as Spotify names them.
pub(crate) fn credit_sources(app: &App, uri: &str) -> Vec<String> {
    full_credits(app, uri)
        .map(|credits| credits.sources.clone())
        .unwrap_or_default()
}

/// Who made the playing thing, from what the app already holds: the song's
/// artists and its album's, from the song's details, or a local file's
/// tags; an episode's podcast and publisher.
fn credit_rows(app: &App, now: &NowPlaying) -> Vec<Credit> {
    let locale = app.locale;
    if now.is_episode {
        let show = now.show_id.as_deref().and_then(|id| app.known_show(id));
        let name = show
            .map(|show| show.name.clone())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| now.subtitle.clone());
        if name.is_empty() {
            return Vec::new();
        }
        let publisher = show.map(|show| show.publisher.trim()).unwrap_or("");
        let role = if publisher.is_empty() {
            gettext(locale, "Podcast").into_owned()
        } else {
            gettext(locale, "Podcast • {publisher}").replace("{publisher}", publisher)
        };
        return vec![Credit {
            name,
            page: now.show_id.clone().map(Page::Show),
            role,
            artist_uri: None,
        }];
    }
    let artist = |artist: &ArtistRef, role: &str| Credit {
        name: artist.name.clone(),
        page: artist.id.clone().map(Page::Artist),
        role: role.to_string(),
        artist_uri: artist.id.as_ref().map(|id| format!("spotify:artist:{id}")),
    };
    let artist_role = gettext(locale, "Artist");
    let mut rows: Vec<Credit> = now
        .artists
        .iter()
        .filter(|artist| !artist.name.is_empty())
        .map(|found| artist(found, &artist_role))
        .collect();
    // The album's artists, where they are not the song's: a compilation's
    // Various Artists, or the band behind a guest's track.
    let album = now
        .id
        .as_deref()
        .and_then(|id| app.track_cache.get(id))
        .and_then(|track| track.album.as_ref())
        .filter(|album| !album.artists.is_empty())
        .or_else(|| now.album_id.as_deref().and_then(|id| app.known_album(id)));
    if let Some(album) = album {
        let album_role = gettext(locale, "Album artist");
        for found in &album.artists {
            let credited = now.artists.iter().any(|artist| {
                (artist.id.is_some() && artist.id == found.id) || artist.name == found.name
            });
            if !credited && !found.name.is_empty() {
                rows.push(artist(found, &album_role));
            }
        }
    }
    rows
}

/// Who made the playing thing: the first few people from Spotify's full
/// credits, with Show all for the rest, or the artists the app already
/// knows while those are on the way or when Spotify has none.
fn credits(app: &mut App, ui: &mut egui::Ui, now: &NowPlaying) {
    let palette = app.palette;
    let locale = app.locale;
    if !now.is_episode && !app.credits.contains_key(&now.uri) {
        app.actions.push(Action::LoadCredits(now.uri.clone()));
    }
    let full = (!now.is_episode)
        .then(|| full_credits(app, &now.uri))
        .flatten()
        .map(crate::credits::Credits::people);
    let show_all = full.is_some();
    let rows: Vec<Credit> = match full {
        Some(people) => people
            .into_iter()
            .take(CARD_CREDITS)
            .map(person_credit)
            .collect(),
        None => credit_rows(app, now),
    };
    if rows.is_empty() {
        return;
    }
    let title = gettext(locale, "Credits");
    let mut open = None;
    let mut follow = None;
    let mut all = false;
    card_with(
        ui,
        &palette,
        &title,
        |ui| {
            if show_all {
                let link = theme::link(
                    ui,
                    gettext(locale, "Show all"),
                    theme::semibold(13.0),
                    palette.secondary,
                );
                all = link.clicked();
            }
        },
        |ui| {
            for (index, row) in rows.iter().enumerate() {
                if index > 0 {
                    ui.add_space(8.0);
                }
                if let Some(event) = credit_row(app, ui, row) {
                    match event {
                        CreditEvent::Open(page) => open = Some(page),
                        CreditEvent::Follow(uri) => follow = Some(uri),
                    }
                }
            }
        },
    );
    if let Some(page) = open {
        app.actions.push(Action::Open(page));
    }
    if let Some(uri) = follow {
        app.actions.push(Action::ToggleSaved(uri));
    }
    if all {
        app.actions
            .push(Action::ShowDialog(crate::model::Dialog::Credits {
                uri: now.uri.clone(),
                title: now.title.clone(),
                artists: now
                    .artists
                    .iter()
                    .map(|artist| artist.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            }));
    }
}

/// What a click on a credit asks for.
pub(crate) enum CreditEvent {
    Open(Page),
    Follow(String),
}

/// One person: their name, a link where they have a page, what they did
/// under it, and Follow at the end for an artist. Shared with the dialog.
pub(crate) fn credit_row(app: &App, ui: &mut egui::Ui, row: &Credit) -> Option<CreditEvent> {
    let palette = app.palette;
    let mut opened = None;
    let mut followed = None;
    egui::Sides::new().shrink_left().show(
        ui,
        |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                let name = match &row.page {
                    Some(_) => theme::link(ui, &row.name, theme::semibold(14.0), palette.text),
                    None => theme::text(ui, &row.name, theme::semibold(14.0), palette.text),
                };
                if name.clicked() {
                    opened = row.page.clone().map(CreditEvent::Open);
                }
                if !row.role.is_empty() {
                    theme::text(ui, &row.role, theme::regular(12.5), palette.secondary);
                }
            });
        },
        |ui| {
            let Some(uri) = &row.artist_uri else {
                return;
            };
            let following = app.is_saved(uri) == Some(true);
            let label = if following {
                pgettext(app.locale, "artist", "Following")
            } else {
                pgettext(app.locale, "artist", "Follow")
            };
            let button = ui.add(
                fastframe_ui::Button::new(&*label)
                    .size(fastframe_ui::Size::Small)
                    .style(&fastframe_ui::button_styles::Pill),
            );
            if button.clicked() {
                followed = Some(CreditEvent::Follow(uri.clone()));
            }
        },
    );
    opened.or(followed)
}
