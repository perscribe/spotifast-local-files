//! The language Spotify is asked to name artists, songs and albums in.
//!
//! Spotify keeps a translated name for some artists and releases: 結束バンド
//! is "kessoku band" in English. Its own apps ask for names in the
//! listener's language with `Accept-Language`, and Spotify's player, Soloist
//! included, reports those. A request without the header gets the original
//! names. Spotifast asks in the interface's language on its Spotify reads,
//! so a song's row and the player bar name it alike, unless Settings turns
//! translated names off.
//!
//! The language is process-wide: every Spotify read asks in it, whichever
//! client or session sends the read.

#[cfg(not(test))]
static LANGUAGE: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);

// Tests run side by side in one process, and many start an app that sets
// the language. Each test thread keeps its own, so what one test asks for
// cannot change the header another one checks.
#[cfg(test)]
thread_local! {
    static LANGUAGE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Ask for names in `language`, a BCP 47 tag, or for the original names.
pub fn set(language: Option<&str>) {
    let language = language.map(str::to_owned);
    #[cfg(not(test))]
    {
        *LANGUAGE.write().unwrap_or_else(|lock| lock.into_inner()) = language;
    }
    #[cfg(test)]
    LANGUAGE.with(|current| *current.borrow_mut() = language);
}

/// The language names are asked for in, or `None` for the original names.
pub fn language() -> Option<String> {
    #[cfg(not(test))]
    {
        LANGUAGE
            .read()
            .unwrap_or_else(|lock| lock.into_inner())
            .clone()
    }
    #[cfg(test)]
    LANGUAGE.with(|current| current.borrow().clone())
}

/// The `Accept-Language` value for `language`, if it is one a header can carry.
fn header_value(language: Option<&str>) -> Option<reqwest::header::HeaderValue> {
    language
        .filter(|tag| !tag.is_empty())
        .and_then(|tag| reqwest::header::HeaderValue::from_str(tag).ok())
}

/// Adds the names language to a request to Spotify. Never use it for a
/// request to anyone else: the language is the listener's to give.
pub fn ask(request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    match header_value(language().as_deref()) {
        Some(value) => request.header(reqwest::header::ACCEPT_LANGUAGE, value),
        None => request,
    }
}

/// The same header for a read over the playback session's spclient.
pub fn headers() -> reqwest::header::HeaderMap {
    let mut headers = reqwest::header::HeaderMap::new();
    if let Some(value) = header_value(language().as_deref()) {
        headers.insert(reqwest::header::ACCEPT_LANGUAGE, value);
    }
    headers
}

/// What the name caches on disk were written in: a language tag, or empty
/// for the original names, as every version before this setting wrote them.
pub fn cache_key(language: Option<&str>) -> &str {
    language.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_language_is_sent() {
        assert_eq!(header_value(Some("en")).unwrap(), "en");
        assert_eq!(header_value(Some("zh-Hant")).unwrap(), "zh-Hant");
        assert!(header_value(None).is_none());
        assert!(header_value(Some("")).is_none());
        assert!(header_value(Some("bad\nvalue")).is_none());
    }

    #[test]
    fn caches_from_before_the_setting_hold_original_names() {
        assert_eq!(cache_key(None), "");
        assert_eq!(cache_key(Some("ja")), "ja");
    }
}
