//! How the listener arranged the sidebar (D138): the order of its links and of the library's
//! parts, and what is switched on or off. Only what was touched is kept, so a link or a part added
//! later shows up by itself.

use std::collections::BTreeMap;

use limusic_core::db::Db;

use super::super::nav::Page;
use super::Part;

/// Native's own keys (D5).
const ORDER_KEY: &str = "native_sidebar_order";
const SHOWN_KEY: &str = "native_sidebar_shown";

/// A link over the library.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(in crate::ui) enum Link {
    Home,
    Search,
    Library,
    Friends,
    History,
    Stats,
    Settings,
}

impl Link {
    pub const ALL: [Link; 7] = [
        Link::Home,
        Link::Search,
        Link::Library,
        Link::Friends,
        Link::History,
        Link::Stats,
        Link::Settings,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Link::Home => "home",
            Link::Search => "search",
            Link::Library => "library",
            Link::Friends => "friends",
            Link::History => "history",
            Link::Stats => "stats",
            Link::Settings => "settings",
        }
    }

    /// Its name's translation key.
    pub fn label(self) -> &'static str {
        match self {
            Link::Home => "nav.home",
            Link::Search => "nav.search",
            Link::Library => "nav.library",
            Link::Friends => "nav.friends",
            Link::History => "nav.history",
            Link::Stats => "nav.stats",
            Link::Settings => "nav.settings",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Link::Home => "Home01Icon",
            Link::Search => "Search01Icon",
            Link::Library => "LibraryIcon",
            Link::Friends => "UserMultiple02Icon",
            Link::History => "HistoryIcon",
            Link::Stats => "Chart02Icon",
            Link::Settings => "Settings01Icon",
        }
    }

    /// The page it opens; Settings is a dialog.
    pub fn page(self) -> Option<Page> {
        match self {
            Link::Home => Some(Page::Home),
            Link::Search => Some(Page::Search),
            Link::Library => Some(Page::Library),
            Link::Friends => Some(Page::Friends),
            Link::History => Some(Page::History),
            Link::Stats => Some(Page::Stats),
            Link::Settings => None,
        }
    }
}

/// The sidebar's buttons: key, icon, and the translation key of the name. Folding is not one of
/// them: folded, its button is the way back.
pub(super) const TOOLS: [(&str, &str, &str); 7] = [
    ("customize", "DashboardSquareEditIcon", "customize.title"),
    ("discord", "DiscordIcon", "settings.tabs.discord"),
    ("theme", "Moon02Icon", "sidebar.light_dark"),
    ("find", "Search01Icon", "sidebar.find"),
    ("new_folder", "FolderAddIcon", "folders.new"),
    ("new_playlist", "Add01Icon", "nav.new_playlist"),
    ("filters", "FilterHorizontalIcon", "sidebar.filters"),
];

#[derive(Clone, Default, PartialEq, Debug)]
pub(super) struct Layout {
    /// The keys of the links and of the parts, each in the listener's order.
    order: Vec<String>,
    /// What the listener switched away from how it comes.
    shown: BTreeMap<String, bool>,
}

/// How `key` comes: History has a button of its own in Library, so its link waits to be asked for.
fn comes_on(key: &str) -> bool {
    key != Link::History.key()
}

impl Layout {
    pub fn load(db: &Db) -> Self {
        fn read<T: Default>(db: &Db, key: &str, f: fn(&str) -> serde_json::Result<T>) -> T {
            db.get_setting(key).and_then(|s| f(&s).ok()).unwrap_or_default()
        }
        Layout {
            order: read(db, ORDER_KEY, |s| serde_json::from_str(s)),
            shown: read(db, SHOWN_KEY, |s| serde_json::from_str(s)),
        }
    }

    pub fn save(&self, db: &Db) {
        db.set_setting(ORDER_KEY, &serde_json::json!(self.order).to_string());
        db.set_setting(SHOWN_KEY, &serde_json::json!(self.shown).to_string());
    }

    /// Settings always shows: hidden, a listener who forgot this panel would have no way to it.
    pub fn shows(&self, key: &str) -> bool {
        key == Link::Settings.key() || self.shown.get(key).copied().unwrap_or_else(|| comes_on(key))
    }

    pub fn set_shown(&mut self, key: &str, on: bool) {
        if on == comes_on(key) {
            self.shown.remove(key);
        } else {
            self.shown.insert(key.to_owned(), on);
        }
    }

    pub fn links(&self) -> Vec<Link> {
        let mut links = self.arranged(Link::ALL, Link::key);
        // It came after many had arranged theirs: beside Library, not under Settings.
        if !self.order.iter().any(|k| k == Link::Friends.key()) {
            links.retain(|l| *l != Link::Friends);
            let at = links.iter().position(|l| *l == Link::Library).map_or(0, |at| at + 1);
            links.insert(at, Link::Friends);
        }
        links
    }

    pub fn parts(&self) -> Vec<Part> {
        self.arranged(Part::ALL, Part::key)
    }

    fn arranged<T: Copy, const N: usize>(&self, all: [T; N], key: fn(T) -> &'static str) -> Vec<T> {
        let mut out = all.to_vec();
        out.sort_by_key(|i| {
            self.order.iter().position(|k| k == key(*i)).unwrap_or(self.order.len())
        });
        out
    }

    /// The links or the parts, in their new order.
    pub fn set_order(&mut self, keys: &[&'static str]) {
        self.order.retain(|k| !keys.contains(&k.as_str()));
        self.order.extend(keys.iter().map(|k| (*k).to_owned()));
        if self.links() == Link::ALL && self.parts() == Part::ALL {
            self.order.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_and_parts_keep_their_own_orders() {
        let mut l = Layout::default();
        l.set_order(&["library", "home", "search", "history", "stats", "settings"]);
        l.set_order(&["artists", "pinned", "recent", "folders", "playlists", "albums"]);
        // An order from before there was Friends: it stands beside Library.
        assert_eq!(l.links()[..3], [Link::Library, Link::Friends, Link::Home]);
        assert_eq!(l.parts()[..2], [Part::Artists, Part::Pinned]);
        // Put back by hand, it is as it comes again.
        l.set_order(&Link::ALL.map(Link::key));
        l.set_order(&Part::ALL.map(Part::key));
        assert_eq!(l, Layout::default());
    }

    #[test]
    fn a_link_missing_from_a_stored_order_still_shows() {
        let l = Layout { order: vec!["stats".into(), "home".into()], ..Layout::default() };
        let links = l.links();
        assert_eq!(links[..2], [Link::Stats, Link::Home]);
        assert_eq!(links.len(), Link::ALL.len());
    }

    #[test]
    fn settings_cannot_be_hidden_and_history_waits_to_be_asked_for() {
        let mut l = Layout::default();
        assert!(!l.shows("history") && l.shows("stats"));
        l.set_shown("settings", false);
        assert!(l.shows("settings"));
        let mut l = Layout::default();
        l.set_shown("history", true);
        l.set_shown("artists", false);
        assert!(l.shows("history") && !l.shows("artists"));
        l.set_shown("history", false);
        l.set_shown("artists", true);
        assert_eq!(l, Layout::default());
    }

    #[test]
    fn every_key_is_its_own() {
        let keys = Link::ALL.map(Link::key).into_iter().chain(Part::ALL.map(Part::key));
        let all: Vec<&str> = keys.chain(TOOLS.map(|t| t.0)).collect();
        let once: std::collections::HashSet<&&str> = all.iter().collect();
        assert_eq!(once.len(), all.len());
    }
}
