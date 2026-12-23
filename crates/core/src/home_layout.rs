//! How the listener arranged Home (Edit Home): the order of its sections, the ones switched off,
//! and whether the mood chips and the header's light show. Kept in SQLite under `native_home`
//! (D5: the Tauri app keeps its arrangement in the webview's storage).
//!
//! A section is named by a key that holds in every language: Home's own rows by an `@` name
//! (`@shortcuts`, `@picks`), YouTube's shelves by the kind the innertube crate gives them
//! (`listen_again`), any other shelf by its title. A YouTube title never starts with `@`.

use serde::{Deserialize, Serialize};

use crate::db::Db;

pub const KEY: &str = "native_home";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    /// Section keys, first on the page first. A key missing from it keeps the place it arrives in,
    /// after the ranked ones (`arrange`).
    pub order: Vec<String>,
    pub hidden: Vec<String>,
    /// The mood chips over the feed.
    pub chips: bool,
    /// The playing cover's colours behind the greeting; off, the header keeps the theme's light.
    pub light: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Layout { order: Vec::new(), hidden: Vec::new(), chips: true, light: true }
    }
}

impl Layout {
    pub fn is_default(&self) -> bool {
        *self == Layout::default()
    }

    pub fn shows(&self, key: &str) -> bool {
        !self.hidden.iter().any(|k| k == key)
    }

    /// Where `key` is ranked, if it is.
    pub fn rank(&self, key: &str) -> Option<usize> {
        self.order.iter().position(|k| k == key)
    }

    /// `items` in the listener's order: the ranked ones by rank, then the rest in the order they
    /// came. Sorting only, never filtering: what is hidden is `shows`'s to say.
    pub fn arrange<T>(&self, items: &mut [T], key: impl Fn(&T) -> &str) {
        items.sort_by_key(|i| self.rank(key(i)).unwrap_or(usize::MAX));
    }

    pub fn set_shown(&mut self, key: &str, on: bool) {
        self.hidden.retain(|k| k != key);
        if !on {
            self.hidden.push(key.to_owned());
        }
    }
}

pub fn load(db: &Db) -> Layout {
    db.get_setting(KEY).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn save(db: &Db, layout: &Layout) {
    match serde_json::to_string(layout) {
        Ok(s) => db.set_setting(KEY, &s),
        Err(e) => tracing::warn!("home layout: could not keep it: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn ranked_sections_come_first_and_the_rest_keep_their_order() {
        let layout = Layout { order: keys(&["trending", "@picks"]), ..Layout::default() };
        let mut items = ["@shortcuts", "@picks", "new", "trending", "later"];
        layout.arrange(&mut items, |s| s);
        assert_eq!(items, ["trending", "@picks", "@shortcuts", "new", "later"]);
    }

    #[test]
    fn hiding_and_showing_keeps_one_entry() {
        let mut layout = Layout::default();
        layout.set_shown("trending", false);
        layout.set_shown("trending", false);
        assert_eq!(layout.hidden, ["trending"]);
        assert!(!layout.shows("trending"));
        layout.set_shown("trending", true);
        assert!(layout.shows("trending") && layout.is_default());
    }

    #[test]
    fn a_stored_layout_missing_fields_reads_with_their_defaults() {
        let read: Layout = serde_json::from_str(r#"{"hidden":["@hour"]}"#).unwrap();
        assert!(read.chips && read.light && read.order.is_empty());
        assert_eq!(read.hidden, ["@hour"]);
    }
}
