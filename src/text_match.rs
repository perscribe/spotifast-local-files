//! How the in-app filters match text: the way Spotify's do, regardless of
//! case, accents, width, kana and word order.
//!
//! Both sides go through [`fold`]: NFKD compatibility decomposition (so
//! full-width `ＡＢＣ` is `abc`, half-width `ｶﾀｶﾅ` is `カタカナ`, and a
//! precomposed `é` is the same as `e` plus a combining accent), then the
//! combining marks are dropped, letters are lowercased, `ß` becomes `ss`,
//! hiragana becomes katakana, apostrophes disappear and every run of
//! punctuation and white space becomes one space. A [`Query`] then matches
//! when each of its words occurs somewhere in the folded haystack, in any
//! order, so `queen bohemian` finds "Bohemian Rhapsody" by Queen.

use std::cell::RefCell;

use icu_normalizer::DecomposingNormalizerBorrowed;
use unicode_general_category::{GeneralCategory, get_general_category};

const NFKD: DecomposingNormalizerBorrowed<'static> = DecomposingNormalizerBorrowed::new_nfkd();

/// What a character becomes in folded text.
enum Class {
    Keep,
    /// A word break: white space, punctuation, controls.
    Space,
    /// Nothing: combining marks, apostrophes, invisible format characters.
    Drop,
}

fn class(c: char) -> Class {
    // An apostrophe joins a word rather than breaking it: "dont" finds
    // "Don't", and "don't" finds "Dont".
    if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{02BC}' | '`') {
        return Class::Drop;
    }
    if c.is_whitespace() {
        return Class::Space;
    }
    match get_general_category(c) {
        GeneralCategory::NonspacingMark | GeneralCategory::Format => Class::Drop,
        GeneralCategory::ClosePunctuation
        | GeneralCategory::ConnectorPunctuation
        | GeneralCategory::Control
        | GeneralCategory::DashPunctuation
        | GeneralCategory::FinalPunctuation
        | GeneralCategory::InitialPunctuation
        | GeneralCategory::LineSeparator
        | GeneralCategory::OpenPunctuation
        | GeneralCategory::OtherPunctuation
        | GeneralCategory::ParagraphSeparator
        | GeneralCategory::SpaceSeparator => Class::Space,
        _ => Class::Keep,
    }
}

/// Appends folded characters, collapsing word breaks into single spaces
/// with none at either end.
struct Folder<'a> {
    out: &'a mut String,
    space: bool,
}

impl Folder<'_> {
    fn push(&mut self, c: char) {
        match class(c) {
            Class::Drop => {}
            Class::Space => self.space = !self.out.is_empty(),
            Class::Keep => {
                if std::mem::take(&mut self.space) {
                    self.out.push(' ');
                }
                match c {
                    'ß' => self.out.push_str("ss"),
                    'ς' => self.out.push('σ'),
                    // Hiragana to katakana, the same sounds in the other
                    // script (NFKD has already split off the voicing marks).
                    '\u{3041}'..='\u{3096}' | '\u{309D}'..='\u{309E}' => {
                        self.out.push(char::from_u32(c as u32 + 0x60).unwrap_or(c))
                    }
                    _ => self.out.push(c),
                }
            }
        }
    }

    /// Ends a field, so the next one starts a new word.
    fn field_break(&mut self) {
        self.space = !self.out.is_empty();
    }
}

fn fold_field(folder: &mut Folder<'_>, text: &str) {
    if text.is_ascii() {
        // ASCII needs no decomposition, and lowercases one to one.
        for c in text.chars() {
            folder.push(c.to_ascii_lowercase());
        }
    } else {
        for c in NFKD.normalize_iter(text.chars()) {
            for lower in c.to_lowercase() {
                folder.push(lower);
            }
        }
    }
}

/// Folds `fields` into `out` (cleared first), with a word break between
/// fields.
pub fn fold_fields_into<'a>(fields: impl IntoIterator<Item = &'a str>, out: &mut String) {
    out.clear();
    let mut folder = Folder { out, space: false };
    for field in fields {
        fold_field(&mut folder, field);
        folder.field_break();
    }
}

/// Folds several fields into one haystack, with a word break between them.
pub fn fold_fields<'a>(fields: impl IntoIterator<Item = &'a str>) -> String {
    let mut out = String::new();
    fold_fields_into(fields, &mut out);
    out
}

/// The form of `text` both sides of a match are compared in.
pub fn fold(text: &str) -> String {
    fold_fields([text])
}

/// A filter's text, folded once and matched against many haystacks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    folded: String,
}

thread_local! {
    /// The haystack folded for the latest unfolded match, reused so
    /// filtering a list allocates nothing per row.
    static HAYSTACK: RefCell<String> = const { RefCell::new(String::new()) };
}

impl Query {
    pub fn new(text: &str) -> Self {
        Self { folded: fold(text) }
    }

    /// A query from text [`fold`] has already folded.
    pub fn from_folded(folded: &str) -> Self {
        Self {
            folded: folded.to_string(),
        }
    }

    /// Nothing to look for, so everything matches.
    pub fn is_empty(&self) -> bool {
        self.folded.is_empty()
    }

    /// The folded text, for keying caches: two inputs that fold the same
    /// show the same matches.
    pub fn as_str(&self) -> &str {
        &self.folded
    }

    /// Whether every word of the query occurs in `haystack`, which
    /// [`fold`] or [`fold_fields`] produced.
    pub fn matches_folded(&self, haystack: &str) -> bool {
        self.is_empty() || self.folded.split(' ').all(|word| haystack.contains(word))
    }

    /// Whether every word of the query occurs in `text`.
    pub fn matches(&self, text: &str) -> bool {
        self.matches_fields([text])
    }

    /// Whether every word of the query occurs somewhere among `fields`,
    /// each word in any of them: `queen bohemian` matches a song titled
    /// "Bohemian Rhapsody" whose artist is Queen.
    pub fn matches_fields<'a>(&self, fields: impl IntoIterator<Item = &'a str>) -> bool {
        if self.is_empty() {
            return true;
        }
        HAYSTACK.with(|buffer| match buffer.try_borrow_mut() {
            Ok(mut buffer) => {
                fold_fields_into(fields, &mut buffer);
                self.matches_folded(&buffer)
            }
            // Only reachable if a field iterator itself matches text.
            Err(_) => self.matches_folded(&fold_fields(fields)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finds(query: &str, haystack: &str) -> bool {
        Query::new(query).matches(haystack)
    }

    #[test]
    fn accents_and_case_are_ignored() {
        assert!(finds("beyonce", "Beyoncé"));
        assert!(finds("BEYONCÉ", "beyonce"));
        assert!(finds("senorita", "Señorita"));
        assert!(finds("señorita", "SENORITA"));
        assert!(finds("motorhead", "Motörhead"));
    }

    #[test]
    fn decomposed_tags_match_composed_typing() {
        let nfd = "Beyonce\u{301}";
        let nfc = "Beyonc\u{e9}";
        assert!(finds(nfc, nfd));
        assert!(finds(nfd, nfc));
        assert_eq!(fold(nfd), fold(nfc));
    }

    #[test]
    fn width_variants_are_the_same_letters() {
        assert!(finds("abc", "ＡＢＣ"));
        assert!(finds("ＡＢＣ", "abc"));
        assert!(finds("カタカナ", "ｶﾀｶﾅ"));
        assert!(finds("ｶﾀｶﾅ", "カタカナ"));
        // Half-width voiced kana carry their mark separately.
        assert_eq!(fold("ｶﾞ"), fold("ガ"));
    }

    #[test]
    fn hiragana_and_katakana_match_each_other() {
        assert!(finds("ひらがな", "ヒラガナ"));
        assert!(finds("カタカナ", "かたかな"));
        assert!(finds("ゆめ", "夢のユメ"));
    }

    #[test]
    fn sharp_s_matches_double_s() {
        assert!(finds("strasse", "Straße"));
        assert!(finds("straße", "STRASSE"));
        assert!(finds("STRAẞE", "strasse"));
    }

    #[test]
    fn turkish_dotted_capital_i_folds_without_panicking() {
        assert_eq!(fold("İstanbul"), "istanbul");
        assert!(finds("istanbul", "İSTANBUL"));
        assert!(finds("İ", "i"));
        assert!(finds("ı", "ı"));
    }

    #[test]
    fn korean_and_chinese_substrings_still_match() {
        assert!(finds("방탄", "방탄소년단"));
        assert!(finds("소년", "방탄소년단"));
        assert!(!finds("소녀시대", "방탄소년단"));
        assert!(finds("周杰", "周杰倫"));
        assert!(finds("杰倫", "周杰倫 晴天"));
        assert!(!finds("周星", "周杰倫"));
    }

    #[test]
    fn words_match_in_any_order_and_any_field() {
        let query = Query::new("bohemian queen");
        assert!(query.matches_fields(["Bohemian Rhapsody", "Queen"]));
        assert!(query.matches("Queen Bohemian Rhapsody"));
        assert!(!query.matches("Bohemian Rhapsody"));
        assert!(Query::new("queen bohemian").matches("Bohemian Rhapsody Queen"));
        // A word never spans two fields.
        assert!(!Query::new("rhapsodyqueen").matches_fields(["Bohemian Rhapsody", "Queen"]));
    }

    #[test]
    fn an_empty_query_matches_everything() {
        assert!(Query::new("").matches("anything"));
        assert!(Query::new("   ").matches(""));
        assert!(Query::new("").is_empty());
        assert!(Query::default().matches_fields(["a", "b"]));
    }

    #[test]
    fn punctuation_and_spaces_break_words_and_apostrophes_join_them() {
        assert_eq!(fold("  AC/DC -- Back  in\tBlack!  "), "ac dc back in black");
        assert!(finds("dont stop", "Don't Stop Me Now"));
        assert!(finds("don’t", "Dont Stop"));
        assert!(finds("ac dc", "AC/DC"));
        assert!(finds("back black", "Back in Black"));
    }

    #[test]
    fn folding_is_idempotent() {
        for text in [
            "Beyoncé",
            "ＡＢＣ",
            "ｶﾞｷﾞ",
            "Straße",
            "İ",
            "AC/DC",
            "ひらがな",
            "방탄",
        ] {
            assert_eq!(fold(&fold(text)), fold(text), "{text}");
        }
        let query = Query::new("Beyoncé Señorita");
        assert_eq!(Query::from_folded(query.as_str()), query);
    }

    #[test]
    fn ascii_fast_path_agrees_with_the_full_fold() {
        let ascii = "Hello, World's  (Remix) $5 & co_op";
        // Push one non-ASCII character to force the decomposing path.
        let full = fold(&format!("{ascii}é"));
        assert_eq!(full, format!("{}e", fold(ascii)));
    }
}
