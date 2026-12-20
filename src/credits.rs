//! A song's credits as Spotify's own clients show them: who performed,
//! wrote and produced it, each with what they did. The Web API has none;
//! the desktop client's **Show credits** reads them over the session from
//! `track-credits-view`, and so does Spotifast (`Engine::credits_json`).
//!
//! The answer names roles ("Performers", "Writers", "Producers"), each with
//! the people in it and their parts ("Main Artist", "Composer"). The panel
//! shows each person once, with all their parts, under three headings.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Credits rarely change once a song is out; a month keeps the cache from
/// asking again for every play without holding a correction forever.
const CACHE_LIFETIME: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// What Spotify answers, kept as it came: anything missing reads as empty.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Credits {
    #[serde(rename = "roleCredits")]
    pub roles: Vec<Role>,
    /// The labels or distributors that supplied the credits.
    #[serde(rename = "sourceNames")]
    pub sources: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Role {
    #[serde(rename = "roleTitle")]
    pub title: String,
    pub artists: Vec<Person>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Person {
    pub name: String,
    /// `spotify:artist:…`, or empty for someone with no artist page, such as
    /// most lyricists and engineers.
    pub uri: String,
    /// What they did: "Main Artist", "Composer", "Mastering Engineer".
    pub subroles: Vec<String>,
}

/// The three headings of Spotify's credits dialog, in its order, and a
/// role it does not name, under its own title.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Group {
    Artist,
    Writing,
    Production,
    Other(String),
}

impl Group {
    fn of(title: &str) -> Self {
        match title.trim().to_lowercase().as_str() {
            "performers" | "performer" | "artists" | "artist" => Self::Artist,
            "writers" | "writer" | "composers" | "lyricists" | "composition & lyrics" => {
                Self::Writing
            }
            "producers" | "producer" | "engineers" | "production & engineering" => Self::Production,
            _ => Self::Other(title.trim().to_string()),
        }
    }

    fn order(&self) -> u8 {
        match self {
            Self::Artist => 0,
            Self::Writing => 1,
            Self::Production => 2,
            Self::Other(_) => 3,
        }
    }
}

/// One person under one heading, with every part they had there.
#[derive(Clone, Debug, PartialEq)]
pub struct Credited {
    pub name: String,
    /// The artist's id, when they have a page.
    pub artist_id: Option<String>,
    pub parts: Vec<String>,
}

impl Credited {
    /// The parts as the card shows them: "Composer • Arranger".
    pub fn parts_line(&self) -> String {
        self.parts.join(" • ")
    }
}

impl Credits {
    /// The people under each heading, in Spotify's order, each named once
    /// per heading with all their parts. Headings with nobody are left out.
    pub fn grouped(&self) -> Vec<(Group, Vec<Credited>)> {
        let mut groups: Vec<(Group, Vec<Credited>)> = Vec::new();
        for role in &self.roles {
            let group = Group::of(&role.title);
            let at = match groups.iter().position(|(found, _)| *found == group) {
                Some(at) => at,
                None => {
                    groups.push((group, Vec::new()));
                    groups.len() - 1
                }
            };
            for person in &role.artists {
                add(&mut groups[at].1, person);
            }
        }
        groups.retain(|(_, people)| !people.is_empty());
        groups.sort_by_key(|(group, _)| group.order());
        groups
    }

    /// Everyone credited, each once, in the dialog's order, with every part
    /// they had under any heading: the card's list.
    pub fn people(&self) -> Vec<Credited> {
        let mut people = Vec::new();
        for (_, group) in self.grouped() {
            for person in group {
                match people
                    .iter_mut()
                    .find(|found: &&mut Credited| same(found, &person))
                {
                    Some(found) => {
                        for part in person.parts {
                            if !found.parts.contains(&part) {
                                found.parts.push(part);
                            }
                        }
                        if found.artist_id.is_none() {
                            found.artist_id = person.artist_id;
                        }
                    }
                    None => people.push(person),
                }
            }
        }
        people
    }

    /// Whether the answer names anyone at all.
    pub fn is_empty(&self) -> bool {
        self.roles.iter().all(|role| {
            role.artists
                .iter()
                .all(|person| person.name.trim().is_empty())
        })
    }

    /// Spotify's answer, or `None` when it is not credits.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let credits: Self = serde_json::from_slice(bytes).ok()?;
        (!credits.is_empty()).then_some(credits)
    }
}

fn add(people: &mut Vec<Credited>, person: &Person) {
    let name = person.name.trim();
    if name.is_empty() {
        return;
    }
    let artist_id = person
        .uri
        .strip_prefix("spotify:artist:")
        .filter(|id| !id.is_empty())
        .map(str::to_string);
    let parts: Vec<String> = person
        .subroles
        .iter()
        .map(|part| capitalised(part.trim()))
        .filter(|part| !part.is_empty())
        .collect();
    let credited = Credited {
        name: name.to_string(),
        artist_id,
        parts: Vec::new(),
    };
    let at = match people.iter().position(|found| same(found, &credited)) {
        Some(at) => at,
        None => {
            people.push(credited);
            people.len() - 1
        }
    };
    for part in parts {
        if !people[at].parts.contains(&part) {
            people[at].parts.push(part);
        }
    }
}

/// The same person: the same artist page, or the same name where either
/// has none.
fn same(a: &Credited, b: &Credited) -> bool {
    match (&a.artist_id, &b.artist_id) {
        (Some(a_id), Some(b_id)) => a_id == b_id,
        _ => a.name.eq_ignore_ascii_case(&b.name),
    }
}

/// "main artist" reads "Main Artist", as the desktop client shows it.
/// Spotify sends some parts in lower case and some capitalised.
fn capitalised(part: &str) -> String {
    part.split(' ')
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Where a song's credits are kept between runs.
pub fn cache_file(dir: &Path, track_id: &str) -> PathBuf {
    dir.join(format!("credits-v1-{track_id}.json"))
}

/// The credits kept for a song, while they are fresh.
pub fn cached(path: &Path) -> Option<Credits> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    if modified.elapsed().unwrap_or(CACHE_LIFETIME) >= CACHE_LIFETIME {
        return None;
    }
    let text = std::fs::read(path).ok()?;
    Credits::parse(&text)
}

/// Keep a song's credits. A failure only costs a request next time.
pub fn store(path: &Path, credits: &Credits) {
    let Some(parent) = path.parent() else {
        return;
    };
    let _ = std::fs::create_dir_all(parent);
    let Ok(text) = serde_json::to_vec(credits) else {
        return;
    };
    // Written beside and moved into place, so a reader never meets half a
    // file.
    let partial = path.with_extension("json.partial");
    if std::fs::write(&partial, text).is_ok() && std::fs::rename(&partial, path).is_err() {
        let _ = std::fs::remove_file(&partial);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = r#"{"trackUri":"spotify:track:x","trackTitle":"Song","roleCredits":[
        {"roleTitle":"Performers","artists":[
          {"uri":"spotify:artist:a","name":"Ado","imageUri":"","subroles":["main artist"],"weight":0.9},
          {"uri":"","name":"Session Singer","subroles":["Background Vocals"]}]},
        {"roleTitle":"Writers","artists":[
          {"uri":"","name":"Syudou","subroles":["Composer","Lyricist"]},
          {"uri":"spotify:artist:a","name":"Ado","subroles":["Lyricist"]}]},
        {"roleTitle":"Producers","artists":[
          {"name":"Syudou","subroles":["Producer"]},
          {"name":"M. Engineer","subroles":["mastering engineer"]}]},
        {"roleTitle":"Writers","artists":[{"name":"Syudou","subroles":["Arranger"]}]}],
      "extendedCredits":[],"sourceNames":["Label"]}"#;

    #[test]
    fn credits_group_under_the_dialogs_headings() {
        let credits = Credits::parse(ANSWER.as_bytes()).unwrap();
        assert_eq!(credits.sources, ["Label"]);
        let grouped = credits.grouped();
        let headings: Vec<_> = grouped.iter().map(|(group, _)| group.clone()).collect();
        assert_eq!(headings, [Group::Artist, Group::Writing, Group::Production]);
        let artist = &grouped[0].1[0];
        assert_eq!(artist.name, "Ado");
        assert_eq!(artist.artist_id.as_deref(), Some("a"));
        assert_eq!(artist.parts_line(), "Main Artist");
        // A second Writers role joins the first, and a name appears once.
        let writing = &grouped[1].1;
        assert_eq!(writing.len(), 2);
        assert_eq!(writing[0].parts_line(), "Composer • Lyricist • Arranger");
        assert_eq!(grouped[2].1[1].parts_line(), "Mastering Engineer");
    }

    #[test]
    fn the_card_names_each_person_once_with_all_their_parts() {
        let credits = Credits::parse(ANSWER.as_bytes()).unwrap();
        let people = credits.people();
        let names: Vec<_> = people.iter().map(|person| person.name.as_str()).collect();
        assert_eq!(names, ["Ado", "Session Singer", "Syudou", "M. Engineer"]);
        assert_eq!(people[0].parts_line(), "Main Artist • Lyricist");
        assert_eq!(
            people[2].parts_line(),
            "Composer • Lyricist • Arranger • Producer"
        );
        assert_eq!(people[2].artist_id, None);
    }

    #[test]
    fn an_answer_without_anyone_is_no_credits() {
        assert_eq!(Credits::parse(br#"{"roleCredits":[]}"#), None);
        assert_eq!(
            Credits::parse(br#"{"roleCredits":[{"roleTitle":"Writers","artists":[]}]}"#),
            None
        );
        assert_eq!(Credits::parse(b"<html>"), None);
    }

    #[test]
    fn an_unknown_role_keeps_its_title_after_the_three() {
        let credits = Credits::parse(
            br#"{"roleCredits":[{"roleTitle":"Musicians","artists":[{"name":"Drummer","subroles":["drums"]}]},
                {"roleTitle":"Performers","artists":[{"name":"Band","subroles":[]}]}]}"#,
        )
        .unwrap();
        let grouped = credits.grouped();
        assert_eq!(grouped[0].0, Group::Artist);
        assert_eq!(grouped[1].0, Group::Other("Musicians".into()));
        assert_eq!(grouped[1].1[0].parts_line(), "Drums");
        assert_eq!(grouped[0].1[0].parts_line(), "");
    }

    #[test]
    fn credits_survive_the_cache() {
        let dir = std::env::temp_dir().join(format!("spotifast-credits-{}", std::process::id()));
        let path = cache_file(&dir, "x");
        let credits = Credits::parse(ANSWER.as_bytes()).unwrap();
        store(&path, &credits);
        assert_eq!(cached(&path), Some(credits));
        assert_eq!(cached(&cache_file(&dir, "missing")), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
