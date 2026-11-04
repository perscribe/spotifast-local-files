//! A virtual playlist of the files found by the playback folder scan.

use crate::model::TableItem;

pub const URI: &str = "spotifast:local-files";

pub fn rows<'a>(uris: impl Iterator<Item = &'a String>) -> Vec<TableItem> {
    let mut rows: Vec<TableItem> = uris
        .map(|uri| (crate::mixed_playback::item_from_uri(uri), None, None))
        .collect();
    rows.sort_by_cached_key(|(item, _, _)| (item.name().to_lowercase(), item.uri().to_string()));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_rows_keep_local_identity_and_decoded_labels() {
        let uris = [
            "spotify:local:Artist:Album:Zulu:120".to_string(),
            "spotify:local:A+B:C%2BD:Alpha+song:180".to_string(),
        ];
        let rows = rows(uris.iter());
        assert_eq!(rows[0].0.name(), "Alpha song");
        assert_eq!(rows[0].0.uri(), uris[1]);
        assert_eq!(rows[0].0.duration_ms(), 180000);
        let crate::api::models::PlayableItem::Track(track) = &rows[0].0 else {
            panic!()
        };
        assert!(track.is_local);
        assert_eq!(track.artists[0].name, "A B");
        assert_eq!(track.album.as_ref().unwrap().name, "C+D");
        assert_eq!(
            crate::model::Page::from_uri(URI),
            Some(crate::model::Page::LocalFiles)
        );
        assert_eq!(
            crate::model::Page::decode(&crate::model::Page::LocalFiles.encode()),
            Some(crate::model::Page::LocalFiles)
        );
    }
}
