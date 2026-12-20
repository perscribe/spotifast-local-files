//! Finding Japanese names by their romaji, offline: `kaibutsu` finds 怪物,
//! `harujion` finds ハルジオン and `tokyo` finds 東京.
//!
//! [`crate::text_match`] calls [`matches`] for a query word made only of
//! Latin letters that the folded haystack does not contain as it is. The
//! haystack's kana and kanji become a lattice: each kana stands for its
//! sounds, and each kanji for its readings from `assets/readings/kanji.txt`
//! (Unihan's, for the kanji of JIS X 0208 and the Jōyō list). The word
//! matches when it spells a path through consecutive characters.
//!
//! Spelling varies, so both sides are compared in one form:
//! - Kunrei and Nihon-shiki spellings become Hepburn (`si` is `shi`, `tu`
//!   is `tsu`, `sya` is `sha`), and `m` before `b` or `p` is `n`.
//! - A doubled letter counts once, and so does a long vowel: `toukyou`,
//!   `tookyoo` and `tokyo` are the same, as are `gakkou` and `gakou`.
//!
//! Compounds sound different from their parts, so a kanji also offers its
//! reading with the first sound voiced after another kanji (時々 is
//! `tokidoki`, 日本 is `nippon`), cut short before another kanji (学校 is
//! `gakkou`), and without the trailing kana that okurigana spell out (怪しい
//! is `ayashii`).
//!
//! Folding drops the voicing marks, so a kana in the haystack also stands
//! for its voiced sounds: カ is `ka` or `ga`, ハ is `ha`, `ba`, `pa` or `wa`.
//! The filters already treat カ and ガ as the same, and this follows them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;

/// The readings, one kanji per line, then its readings in katakana.
const READINGS: &str = include_str!("../assets/readings/kanji.txt");

/// The longest query word tried, in letters, so a path fits a `u64` mask.
const LONGEST_WORD: usize = 63;

/// The fewest letters a word needs: a single letter would find nearly
/// every Japanese name.
const SHORTEST_WORD: usize = 2;

/// How many haystacks' lattices are kept between keystrokes.
const CACHED_LATTICES: usize = 4096;

fn readings() -> &'static HashMap<char, Vec<&'static str>> {
    static TABLE: OnceLock<HashMap<char, Vec<&'static str>>> = OnceLock::new();
    TABLE.get_or_init(|| {
        READINGS
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| {
                let mut parts = line.split(' ');
                let kanji = parts.next()?.chars().next()?;
                Some((kanji, parts.filter(|r| !r.is_empty()).collect()))
            })
            .collect()
    })
}

fn is_kanji(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{2FFFF}')
}

fn is_kana(c: char) -> bool {
    matches!(c, '\u{3041}'..='\u{309F}' | '\u{30A0}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}')
}

/// The kanji iteration mark: 時々 repeats 時.
const REPEAT: char = '\u{3005}';

fn is_japanese(c: char) -> bool {
    is_kanji(c) || is_kana(c) || c == REPEAT
}

/// A kana's sound in Hepburn, before [`canonical`] spelling. Hiragana are
/// read as their katakana.
fn kana_sound(c: char) -> Option<&'static str> {
    let c = match c {
        '\u{3041}'..='\u{3096}' => char::from_u32(c as u32 + 0x60)?,
        _ => c,
    };
    Some(match c {
        'ァ' | 'ア' => "a",
        'ィ' | 'イ' => "i",
        'ゥ' | 'ウ' => "u",
        'ェ' | 'エ' => "e",
        'ォ' | 'オ' => "o",
        'ヵ' | 'カ' => "ka",
        'ガ' => "ga",
        'キ' => "ki",
        'ギ' => "gi",
        'ク' | 'ㇰ' => "ku",
        'グ' => "gu",
        'ヶ' | 'ケ' => "ke",
        'ゲ' => "ge",
        'コ' => "ko",
        'ゴ' => "go",
        'サ' => "sa",
        'ザ' => "za",
        'シ' | 'ㇱ' => "shi",
        'ジ' | 'ヂ' => "ji",
        'ス' | 'ㇲ' => "su",
        'ズ' | 'ヅ' => "zu",
        'セ' => "se",
        'ゼ' => "ze",
        'ソ' => "so",
        'ゾ' => "zo",
        'タ' => "ta",
        'ダ' => "da",
        'チ' => "chi",
        'ツ' => "tsu",
        'テ' => "te",
        'デ' => "de",
        'ト' | 'ㇳ' => "to",
        'ド' => "do",
        'ナ' => "na",
        'ニ' => "ni",
        'ヌ' | 'ㇴ' => "nu",
        'ネ' => "ne",
        'ノ' => "no",
        'ハ' | 'ㇵ' => "ha",
        'バ' => "ba",
        'パ' => "pa",
        'ヒ' | 'ㇶ' => "hi",
        'ビ' => "bi",
        'ピ' => "pi",
        'フ' | 'ㇷ' => "fu",
        'ブ' => "bu",
        'プ' => "pu",
        'ヘ' | 'ㇸ' => "he",
        'ベ' => "be",
        'ペ' => "pe",
        'ホ' | 'ㇹ' => "ho",
        'ボ' => "bo",
        'ポ' => "po",
        'マ' => "ma",
        'ミ' => "mi",
        'ム' | 'ㇺ' => "mu",
        'メ' => "me",
        'モ' => "mo",
        'ャ' | 'ヤ' => "ya",
        'ュ' | 'ユ' => "yu",
        'ョ' | 'ヨ' => "yo",
        'ラ' | 'ㇻ' => "ra",
        'リ' | 'ㇼ' => "ri",
        'ル' | 'ㇽ' => "ru",
        'レ' | 'ㇾ' => "re",
        'ロ' | 'ㇿ' => "ro",
        'ヮ' | 'ワ' => "wa",
        'ヰ' => "i",
        'ヱ' => "e",
        'ヲ' => "o",
        'ン' => "n",
        'ヴ' => "vu",
        'ヷ' => "va",
        'ヸ' => "vi",
        'ヹ' => "ve",
        'ヺ' => "vo",
        // The small tsu doubles the next consonant, and the long mark
        // the vowel before: both vanish in the compared form.
        'ッ' | 'ー' | 'ヽ' | 'ヾ' => "",
        _ => return None,
    })
}

/// Small kana that join the kana before them into one sound: キャ, ファ.
fn joins(c: char) -> bool {
    matches!(
        c,
        'ャ' | 'ュ'
            | 'ョ'
            | 'ァ'
            | 'ィ'
            | 'ゥ'
            | 'ェ'
            | 'ォ'
            | 'ヮ'
            | 'ゃ'
            | 'ゅ'
            | 'ょ'
            | 'ぁ'
            | 'ぃ'
            | 'ぅ'
            | 'ぇ'
            | 'ぉ'
            | 'ゎ'
    )
}

/// The sound of a kana and the small kana joined to it: キ and ャ is `kya`,
/// シ and ャ `sha`, フ and ァ `fa`, ウ and ィ `wi`.
fn joined_sound(base: &str, small: &str) -> String {
    let stem = base.trim_end_matches(['a', 'i', 'u', 'e', 'o']);
    let glide = small.starts_with('y');
    match (stem, glide) {
        // ウィ, ウェ, ウォ.
        ("", false) if base == "u" => format!("w{small}"),
        ("", _) => small.to_string(),
        ("sh" | "ch" | "j", true) => format!("{stem}{}", &small[1..]),
        (_, true) => format!("{stem}{small}"),
        // イェ.
        _ if base == "i" && small == "e" => "ye".to_string(),
        _ => format!("{stem}{small}"),
    }
}

/// Spells `text` the Hepburn way: `si` is `shi`, `tu` is `tsu`, `sya` is
/// `sha`, `ti` is `chi`, `m` before `b` or `p` is `n`, and `tch` is `ch`.
/// Doubled letters and long vowels stay; [`drops`] skips them as a word is
/// compared.
fn canonical(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(b.len() + 2);
    let vowel = |i: usize| b.get(i).is_some_and(|c| b"aiueo".contains(c));
    let mut i = 0;
    while i < b.len() {
        let pair = &b[i..(i + 2).min(b.len())];
        match pair {
            b"sh" | b"ch" | b"ts" => {
                out.push_str(std::str::from_utf8(pair).unwrap_or_default());
                i += 2;
            }
            b"sy" if vowel(i + 2) => {
                out.push_str("sh");
                i += 2;
            }
            b"ty" | b"cy" if vowel(i + 2) => {
                out.push_str("ch");
                i += 2;
            }
            b"zy" | b"jy" | b"dy" if vowel(i + 2) => {
                out.push('j');
                i += 2;
            }
            b"si" => {
                out.push_str("shi");
                i += 2;
            }
            b"ti" => {
                out.push_str("chi");
                i += 2;
            }
            b"tu" => {
                out.push_str("tsu");
                i += 2;
            }
            b"hu" => {
                out.push_str("fu");
                i += 2;
            }
            b"zi" | b"di" => {
                out.push_str("ji");
                i += 2;
            }
            b"du" => {
                out.push_str("zu");
                i += 2;
            }
            b"tc" if b.get(i + 2) == Some(&b'h') => i += 1,
            b"mb" | b"mp" => {
                out.push('n');
                i += 1;
            }
            _ => {
                out.push(b[i] as char);
                i += 1;
            }
        }
    }
    out
}

/// Whether letter `c` is skipped after `previous` in the compared form: a
/// doubled letter, and a long vowel (`aa`, `ii`, `uu`, `ee`, `oo`, `ou`).
fn drops(previous: Option<u8>, c: u8) -> bool {
    let Some(previous) = previous else {
        return false;
    };
    c == previous || (previous == b'o' && c == b'u')
}

/// The word in the compared form, or `None` when it is no romaji to try.
fn compared_word(word: &str) -> Option<Vec<u8>> {
    if !word.bytes().all(|c| c.is_ascii_lowercase()) {
        return None;
    }
    let mut out = Vec::with_capacity(word.len());
    for c in canonical(word).bytes() {
        if !drops(out.last().copied(), c) {
            out.push(c);
        }
    }
    (SHORTEST_WORD..=LONGEST_WORD)
        .contains(&out.len())
        .then_some(out)
}

/// `sound` with its first consonant voiced, as after another kanji or in
/// a kana whose voicing mark folding dropped.
fn voiced(sound: &str, out: &mut Vec<String>) {
    let (heads, rest): (&[&str], &str) = if let Some(rest) = sound.strip_prefix("sh") {
        (&["j"], rest)
    } else if let Some(rest) = sound.strip_prefix("ch") {
        (&["j"], rest)
    } else if let Some(rest) = sound.strip_prefix("ts") {
        (&["z"], rest)
    } else {
        match sound.as_bytes().first() {
            Some(b'k') => (&["g"], &sound[1..]),
            Some(b's') => (&["z"], &sound[1..]),
            Some(b't') => (&["d"], &sound[1..]),
            Some(b'h' | b'f') => (&["b", "p"], &sound[1..]),
            _ => return,
        }
    };
    for head in heads {
        out.push(format!("{head}{rest}"));
    }
}

/// The romaji of a reading written in kana, with its small kana joined.
fn reading_sound(kana: &[char]) -> Option<String> {
    let mut out = String::new();
    let mut i = 0;
    while i < kana.len() {
        let base = kana_sound(kana[i])?;
        match kana.get(i + 1) {
            Some(&small) if joins(small) && !base.is_empty() => {
                out.push_str(&joined_sound(base, kana_sound(small)?));
                i += 2;
            }
            _ => {
                out.push_str(base);
                i += 1;
            }
        }
    }
    Some(canonical(&out))
}

/// One character, or a kana and the small kana joined to it, in the
/// haystack: what it may be read as.
#[derive(Debug)]
struct Unit {
    /// Its readings, indices into `Lattice::spans`.
    sounds: std::ops::Range<usize>,
    /// Kana or kanji, so a path through it is more than the plain match
    /// that already failed.
    japanese: bool,
}

/// A haystack read as kana and kanji.
#[derive(Debug, Default)]
struct Lattice {
    units: Vec<Unit>,
    /// Every unit's readings, one after another, which `spans` cut up:
    /// one allocation rather than one for each of a name's hundred or so
    /// readings, since lattices are kept between keystrokes.
    text: String,
    spans: Vec<(u32, u32)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Kanji(char),
    Kana,
    Other,
}

fn kind(c: char, last_kanji: Option<char>) -> Kind {
    if c == REPEAT {
        return last_kanji.map_or(Kind::Other, Kind::Kanji);
    }
    if is_kanji(c) {
        Kind::Kanji(c)
    } else if is_kana(c) {
        Kind::Kana
    } else {
        Kind::Other
    }
}

impl Lattice {
    fn new(haystack: &str) -> Self {
        let chars: Vec<char> = haystack.chars().collect();
        let mut lattice = Lattice::default();
        let mut kinds = Vec::with_capacity(chars.len());
        let mut last_kanji = None;
        for &c in &chars {
            let k = kind(c, last_kanji);
            if let Kind::Kanji(kanji) = k {
                last_kanji = Some(kanji);
            } else if c != REPEAT {
                last_kanji = None;
            }
            kinds.push(k);
        }
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            let start = lattice.spans.len();
            let mut width = 1;
            let japanese = is_japanese(c);
            match kinds[i] {
                Kind::Kanji(kanji) => {
                    let after_kanji = i > 0 && matches!(kinds[i - 1], Kind::Kanji(_));
                    let next = kinds.get(i + 1).copied();
                    lattice.kanji_sounds(kanji, after_kanji, next);
                }
                Kind::Kana => {
                    let small = chars.get(i + 1).copied().filter(|&s| joins(s));
                    if let Some(base) = kana_sound(c) {
                        let sound = match small.and_then(kana_sound) {
                            Some(small) if !base.is_empty() => {
                                width = 2;
                                canonical(&joined_sound(base, small))
                            }
                            _ => canonical(base),
                        };
                        lattice.kana_sounds(c, sound);
                    }
                }
                Kind::Other => match c {
                    // A space inside a field may be skipped, as the plain
                    // match skips it; a field break may not be crossed.
                    ' ' => lattice.append(""),
                    '\n' => {}
                    _ => lattice.append(c.encode_utf8(&mut [0; 4])),
                },
            }
            lattice.units.push(Unit {
                sounds: start..lattice.spans.len(),
                japanese,
            });
            i += width;
        }
        lattice
    }

    fn sound(&self, index: usize) -> &str {
        let (start, end) = self.spans[index];
        &self.text[start as usize..end as usize]
    }

    fn append(&mut self, sound: &str) {
        let start = self.text.len() as u32;
        self.text.push_str(sound);
        self.spans.push((start, self.text.len() as u32));
    }

    /// Adds `sound` to the unit whose readings begin at `start`, once.
    fn push(&mut self, start: usize, sound: String) {
        if !(start..self.spans.len()).any(|index| self.sound(index) == sound) {
            self.append(&sound);
        }
    }

    /// A kana's sounds: its own and, since folding dropped the voicing
    /// marks, the voiced ones; ハ and ヘ also as the particles `wa` and `e`,
    /// and ヲ as `wo`.
    fn kana_sounds(&mut self, c: char, sound: String) {
        let start = self.spans.len();
        let mut more = Vec::new();
        voiced(&sound, &mut more);
        if sound == "u" {
            more.push("vu".to_string());
        }
        match c {
            'ハ' | 'は' => more.push("wa".to_string()),
            'ヘ' | 'へ' => more.push("e".to_string()),
            'ヲ' | 'を' => more.push("wo".to_string()),
            _ => {}
        }
        self.push(start, sound);
        for sound in more {
            self.push(start, canonical(&sound));
        }
    }

    /// A kanji's readings, and the forms they take in compounds: voiced
    /// after another kanji, without a final `ku`, `ki`, `tsu` or `chi`
    /// before one, and without the kana that okurigana after it spell.
    fn kanji_sounds(&mut self, kanji: char, after_kanji: bool, next: Option<Kind>) {
        let start = self.spans.len();
        let Some(readings) = readings().get(&kanji) else {
            return;
        };
        let before_kanji = matches!(next, Some(Kind::Kanji(_)));
        let before_kana = next == Some(Kind::Kana);
        let mut forms: Vec<String> = Vec::new();
        for reading in readings {
            let kana: Vec<char> = reading.chars().collect();
            let mut add = |part: &[char]| {
                if let Some(sound) = reading_sound(part)
                    && !sound.is_empty()
                {
                    forms.push(sound);
                }
            };
            add(&kana);
            if before_kanji
                && kana.len() >= 2
                && matches!(kana.last(), Some('ク' | 'キ' | 'ツ' | 'チ'))
            {
                add(&kana[..kana.len() - 1]);
            }
            if before_kana {
                for cut in 1..kana.len().min(4) {
                    add(&kana[..kana.len() - cut]);
                }
            }
        }
        if after_kanji {
            let mut voiced_forms = Vec::new();
            for form in &forms {
                voiced(form, &mut voiced_forms);
            }
            forms.extend(voiced_forms);
        }
        for form in forms {
            self.push(start, form);
        }
    }

    /// Whether `word`, in the compared form, spells a path through
    /// consecutive units that passes through kana or kanji.
    fn spells(&self, word: &[u8]) -> bool {
        // Bit `p` of `plain[i]` or `japanese[i]`: the first `p` letters of
        // the word end just before unit `i`, through kana or kanji for
        // `japanese`. Any unit may start a path.
        let mut plain = vec![0u64; self.units.len() + 1];
        let mut japanese = vec![0u64; self.units.len() + 1];
        for (i, unit) in self.units.iter().enumerate() {
            plain[i] |= 1;
            for (mask, through) in [(plain[i], unit.japanese), (japanese[i], true)] {
                let mut positions = mask;
                while positions != 0 {
                    let at = positions.trailing_zeros() as usize;
                    positions &= positions - 1;
                    for sound in unit.sounds.clone().map(|index| self.sound(index)) {
                        match advance(word, at, sound) {
                            Step::Spelled if through => return true,
                            Step::Spelled | Step::Failed => {}
                            Step::Reached(next) if through => japanese[i + 1] |= 1 << next,
                            Step::Reached(next) => plain[i + 1] |= 1 << next,
                        }
                    }
                }
            }
        }
        false
    }
}

enum Step {
    /// The word ends within or right after this sound.
    Spelled,
    /// The sound is spelled, and the word goes on from this letter.
    Reached(usize),
    Failed,
}

fn advance(word: &[u8], mut at: usize, sound: &str) -> Step {
    for c in sound.bytes() {
        if at == word.len() {
            return Step::Spelled;
        }
        let previous = at.checked_sub(1).map(|p| word[p]);
        if drops(previous, c) {
            continue;
        }
        if word[at] != c {
            return Step::Failed;
        }
        at += 1;
    }
    if at == word.len() {
        Step::Spelled
    } else {
        Step::Reached(at)
    }
}

thread_local! {
    static LATTICES: RefCell<HashMap<Box<str>, Rc<Lattice>>> = RefCell::new(HashMap::new());
}

/// Whether `word`, a query word [`crate::text_match::fold`] produced, is the
/// romaji of kana or kanji in `haystack`, which it also folded.
pub(crate) fn matches(haystack: &str, word: &str) -> bool {
    if !haystack.chars().any(is_japanese) {
        return false;
    }
    let Some(word) = compared_word(word) else {
        return false;
    };
    let lattice = LATTICES.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(lattice) = cache.get(haystack) {
            return Rc::clone(lattice);
        }
        if cache.len() >= CACHED_LATTICES {
            cache.clear();
        }
        let lattice = Rc::new(Lattice::new(haystack));
        cache.insert(haystack.into(), Rc::clone(&lattice));
        lattice
    });
    lattice.spells(&word)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_match::{Query, fold, fold_fields};

    fn finds(query: &str, name: &str) -> bool {
        Query::new(query).matches_folded(&fold(name))
    }

    #[test]
    fn kanji_are_found_by_their_readings() {
        assert!(finds("kaibutsu", "怪物"));
        assert!(finds("kaibu", "怪物"), "while it is typed");
        assert!(finds("tokyo", "東京"));
        assert!(finds("toukyou", "東京"));
        assert!(finds("ai", "愛"));
        assert!(finds("yoru ni kakeru", "夜に駆ける"));
    }

    #[test]
    fn kana_are_found_by_their_sounds() {
        assert!(finds("harujion", "ハルジオン"));
        assert!(finds("harujion", "はるじおん"));
        assert!(finds("aidoru", "アイドル"));
        assert!(finds("kohi", "コーヒー"));
        assert!(finds("koohii", "コーヒー"));
        assert!(finds("kyou", "きょう"));
        assert!(finds("fanfare", "ファンファーレ"));
        assert!(finds("konnichiwa", "こんにちは"));
    }

    #[test]
    fn spellings_and_long_vowels_are_the_same() {
        assert!(finds("sushi", "すし"));
        assert!(finds("susi", "すし"));
        assert!(finds("tsuki", "月"));
        assert!(finds("tuki", "月"));
        assert!(finds("shimbun", "新聞"));
        assert!(finds("matcha", "抹茶"));
    }

    #[test]
    fn compounds_voice_and_shorten_their_readings() {
        assert!(finds("tokidoki", "時々"));
        assert!(finds("nippon", "日本"));
        assert!(finds("nihon", "日本"));
        assert!(finds("gakkou", "学校"));
        assert!(finds("kessoku bando", "結束バンド"));
        assert!(finds("ayashii", "怪しい"));
    }

    #[test]
    fn mixed_names_match_word_by_word() {
        let haystack = fold_fields(["怪物", "YOASOBI", "怪物 / 優しい彗星"]);
        assert!(Query::new("yoasobi kaibutsu").matches_folded(&haystack));
        assert!(!Query::new("yoasobi kaibutsux").matches_folded(&haystack));
    }

    #[test]
    fn wrong_romaji_and_latin_names_find_nothing_new() {
        assert!(!finds("kaibutsu", "怪獣"));
        assert!(!finds("love", "愛"));
        assert!(!finds("tokyo", "大阪"));
        assert!(!finds("k", "カ"), "one letter is too short");
        // A latin haystack is never read as romaji, so a doubled letter is
        // not skipped there.
        assert!(!finds("boook", "Book"));
        // Nor in the Latin part of a Japanese one.
        assert!(!finds("boook", "Book 本"));
    }

    #[test]
    fn a_path_never_crosses_fields() {
        let haystack = fold_fields(["怪", "物"]);
        assert!(!Query::new("kaibutsu").matches_folded(&haystack));
    }

    #[test]
    fn every_reading_spells_a_sound() {
        for (kanji, readings) in readings() {
            for reading in readings {
                let kana: Vec<char> = reading.chars().collect();
                let sound = reading_sound(&kana);
                assert!(
                    sound.as_deref().is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_lowercase())),
                    "{kanji} {reading} gave {sound:?}"
                );
            }
        }
        assert!(readings().len() > 6000);
    }

    #[test]
    fn a_long_list_filters_quickly() {
        let names: Vec<String> = (0..2000)
            .map(|i| {
                fold_fields([
                    &format!("怪物と夜に駆ける優しい彗星 {i}"),
                    "結束バンド",
                    "東京の空",
                ])
            })
            .collect();
        let query = Query::new("hoshi kessoku");
        let started = std::time::Instant::now();
        // A word spelled almost all the way through each name, then not.
        let missing = Query::new("kaibutsutoyorunikakeruyasashiisuiseix");
        for _ in 0..3 {
            assert_eq!(
                names.iter().filter(|n| query.matches_folded(n)).count(),
                2000
            );
            assert_eq!(
                names.iter().filter(|n| missing.matches_folded(n)).count(),
                0
            );
        }
        // Generous for a loaded test machine.
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }
}
