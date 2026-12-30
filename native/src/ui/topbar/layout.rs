//! What the top bar holds, where, and what of it is drawn now (D157): the listener's own icons at
//! the left and the right of the search field, in their order.

use limusic_core::db::Db;
use serde_json::{json, Value};

use super::super::sidebar::layout::Link;
use crate::i18n::t;

/// Native's own key (D5).
const KEY: &str = "native_topbar";

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(in crate::ui) enum Item {
    Logo,
    Back,
    Forward,
    Refresh,
    /// The search field. It is on or off: its place is always the middle.
    Search,
    Discord,
    LastFm,
    ListenBrainz,
    Together,
    Theater,
    Mini,
    Account,
    /// One of the sidebar's links.
    Go(Link),
    Bell,
    /// Your own face, those of the friends who are here, and the list of everyone.
    Friends,
    Palette,
    Effects,
    Equalizer,
    Sleep,
    Theme,
    Divider(u8),
}

use Item::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::ui) enum Side {
    Left,
    Right,
}

/// Friends come and go, so they stand where they push nothing else along.
const LEFT: [Item; 6] = [Logo, Back, Forward, Refresh, Divider(2), Friends];
const RIGHT: [Item; 9] =
    [Discord, LastFm, ListenBrainz, Divider(0), Together, Theater, Mini, Divider(1), Account];

impl Item {
    pub const ALL: [Item; 28] = [
        Logo,
        Back,
        Forward,
        Refresh,
        Search,
        Go(Link::Home),
        Go(Link::Library),
        Go(Link::History),
        Go(Link::Stats),
        Go(Link::Settings),
        Bell,
        Friends,
        Palette,
        Effects,
        Equalizer,
        Sleep,
        Theme,
        Discord,
        LastFm,
        ListenBrainz,
        Together,
        Theater,
        Mini,
        Account,
        Divider(0),
        Divider(1),
        Divider(2),
        Divider(3),
    ];

    pub fn key(self) -> &'static str {
        match self {
            Logo => "logo",
            Back => "back",
            Forward => "forward",
            Refresh => "refresh",
            Search => "search",
            Discord => "discord",
            LastFm => "lastfm",
            ListenBrainz => "listenbrainz",
            Together => "together",
            Theater => "theater",
            Mini => "mini",
            Account => "account",
            Go(link) => link.key(),
            Bell => "bell",
            Friends => "friends",
            Palette => "palette",
            Effects => "effects",
            Equalizer => "equalizer",
            Sleep => "sleep",
            Theme => "theme",
            Divider(n) => ["divider1", "divider2", "divider3", "divider4"][n as usize],
        }
    }

    fn from_key(key: &str) -> Option<Item> {
        Item::ALL.into_iter().find(|i| i.key() == key)
    }

    pub fn name(self) -> String {
        t(match self {
            Discord => return "Discord".into(),
            LastFm => return "Last.fm".into(),
            ListenBrainz => return "ListenBrainz".into(),
            Logo => "customize.logo",
            Back => "common.back",
            Forward => "common.forward",
            Refresh => "common.refresh",
            Search => "customize.search_field",
            Together => "nav.listen_together",
            Theater => "player.theater_mode",
            Mini => "customize.mini_player",
            Account => "nav.account",
            Go(link) => link.label(),
            Bell => "notifications.title",
            Friends => "friends.title",
            Palette => "dialogs.link.command_menu",
            Effects => "dialogs.tempo_pitch.title",
            Equalizer => "dialogs.equalizer.title",
            Sleep => "player.sleep_timer",
            Theme => "sidebar.light_dark",
            Divider(_) => "customize.divider",
        })
    }

    /// Its icon; the logo and a divider are drawn, not named.
    pub fn icon(self) -> &'static str {
        match self {
            Logo | Divider(_) => "",
            Back => "ArrowLeft01Icon",
            Forward => "ArrowRight01Icon",
            Refresh => "Refresh03Icon",
            Search => "Search01Icon",
            Discord => "DiscordIcon",
            LastFm => "LastFmIcon",
            ListenBrainz => "ListenBrainzIcon",
            Together => "UserGroup02Icon",
            Theater => "CameraVideoIcon",
            Mini => "MinimizeScreenIcon",
            Account => "UserCircleIcon",
            Go(link) => link.icon(),
            Bell => "Notification01Icon",
            Friends => "UserMultiple02Icon",
            Palette => "SearchList01Icon",
            Effects => "PreferenceVerticalIcon",
            Equalizer => "AudioLinesIcon",
            Sleep => "Clock01Icon",
            Theme => "Moon02Icon",
        }
    }

    /// Something that shows only while it is on, unless the listener wants it there always.
    pub fn is_service(self) -> bool {
        matches!(self, Discord | LastFm | ListenBrainz)
    }

    pub fn is_divider(self) -> bool {
        matches!(self, Divider(_))
    }

    /// How wide the bar draws it. The account's width is its own (a name, or Sign in), and so is
    /// the friends' (as many as are here).
    pub fn width(self) -> f32 {
        match self {
            Logo => 24.,
            Back | Forward | Refresh => 36.,
            Divider(_) => 9.,
            _ => 32.,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub(in crate::ui) struct Bar {
    left: Vec<Item>,
    right: Vec<Item>,
    search: bool,
    /// The services the listener wants drawn while they are off too, or not.
    always: Vec<(Item, bool)>,
}

impl gpui::Global for Bar {}

impl Default for Bar {
    fn default() -> Self {
        Bar { left: LEFT.into(), right: RIGHT.into(), search: true, always: Vec::new() }
    }
}

impl Bar {
    pub fn load(db: &Db) -> Self {
        let saved = db.get_setting(KEY).and_then(|s| serde_json::from_str(&s).ok());
        saved.map_or_else(Bar::default, |v| Bar::read(&v))
    }

    pub fn save(&self, db: &Db) {
        db.set_setting(KEY, &self.json().to_string());
    }

    /// What was taken off is named, so an icon the bar gains in a later version shows by itself.
    fn json(&self) -> Value {
        let keys = |items: &[Item]| items.iter().map(|i| i.key()).collect::<Vec<_>>();
        let off: Vec<Item> = Self::comes_with().filter(|i| !self.has(*i)).collect();
        let always = |on: bool| -> Vec<_> {
            self.always.iter().filter(|(_, a)| *a == on).map(|(i, _)| i.key()).collect()
        };
        json!({
            "left": keys(&self.left),
            "right": keys(&self.right),
            "always": always(true),
            "not_always": always(false),
            "off": keys(&off),
        })
    }

    fn read(v: &Value) -> Self {
        let items = |key: &str| -> Vec<Item> {
            let keys = v[key].as_array().into_iter().flatten();
            keys.filter_map(|k| Item::from_key(k.as_str()?)).collect()
        };
        let off = items("off");
        let mut bar = Bar { left: Vec::new(), right: Vec::new(), search: false, always: vec![] };
        for (side, key) in [(Side::Left, "left"), (Side::Right, "right")] {
            for item in items(key).into_iter().filter(|i| *i != Search) {
                bar.put(item, side, usize::MAX);
            }
        }
        for (key, on) in [("always", true), ("not_always", false)] {
            for item in items(key).into_iter().filter(|i| i.is_service()) {
                bar.set_always(item, on);
            }
        }
        for item in Self::comes_with() {
            if !bar.has(item) && (item == Account || !off.contains(&item)) {
                bar.add(item);
            }
        }
        bar
    }

    /// What the bar comes with, less the dividers: one taken off is not missed.
    fn comes_with() -> impl Iterator<Item = Item> {
        LEFT.into_iter().chain([Search]).chain(RIGHT).filter(|i| !i.is_divider())
    }

    pub fn side(&self, side: Side) -> &[Item] {
        match side {
            Side::Left => &self.left,
            Side::Right => &self.right,
        }
    }

    pub fn find(&self, item: Item) -> Option<(Side, usize)> {
        [Side::Left, Side::Right]
            .into_iter()
            .find_map(|side| self.side(side).iter().position(|i| *i == item).map(|at| (side, at)))
    }

    pub fn has(&self, item: Item) -> bool {
        if item == Search {
            self.search
        } else {
            self.find(item).is_some()
        }
    }

    /// None until the listener picks.
    pub fn always(&self, item: Item) -> Option<bool> {
        self.always.iter().find(|(i, _)| *i == item).map(|(_, on)| *on)
    }

    pub fn set_always(&mut self, item: Item, on: bool) {
        self.always.retain(|(i, _)| *i != item);
        self.always.push((item, on));
    }

    pub fn put(&mut self, item: Item, side: Side, at: usize) {
        self.take(item);
        if item == Search {
            self.search = true;
            return;
        }
        let items = match side {
            Side::Left => &mut self.left,
            Side::Right => &mut self.right,
        };
        items.insert(at.min(items.len()), item);
    }

    /// `item` out of the bar, to be put somewhere else.
    pub fn take(&mut self, item: Item) {
        if item == Search {
            self.search = false;
        }
        self.left.retain(|i| *i != item);
        self.right.retain(|i| *i != item);
    }

    /// The account always stays: it is the only way to sign in.
    pub fn remove(&mut self, item: Item) {
        if item != Account {
            self.take(item);
        }
    }

    /// Back where it comes from, after the neighbour it follows there. What the bar does not come
    /// with goes next to the middle, a link at the left as the browser's buttons are.
    pub fn add(&mut self, item: Item) {
        for (side, all) in [(Side::Left, &LEFT[..]), (Side::Right, &RIGHT[..])] {
            if let Some(i) = all.iter().position(|x| *x == item) {
                let here = self.side(side);
                let after = |n: &Item| here.iter().position(|x| x == n);
                let at = all[..i].iter().rev().find_map(after).map_or(0, |p| p + 1);
                return self.put(item, side, at);
            }
        }
        match item {
            Go(_) => self.put(item, Side::Left, usize::MAX),
            // Between two icons, or it would not be drawn.
            Divider(_) => self.put(item, Side::Right, 1),
            _ => self.put(item, Side::Right, 0),
        }
    }

    /// Where one step to the left or the right takes `item`, over the middle too.
    pub fn next_to(&self, item: Item, right: bool) -> Option<(Side, usize)> {
        let (side, at) = self.find(item)?;
        match (right, side) {
            (true, _) if at + 1 < self.side(side).len() => Some((side, at + 1)),
            (true, Side::Left) => Some((Side::Right, 0)),
            (false, _) if at > 0 => Some((side, at - 1)),
            (false, Side::Right) => Some((Side::Left, self.left.len())),
            _ => None,
        }
    }

    /// What can still be put in, one divider at a time.
    pub fn missing(&self) -> Vec<Item> {
        let mut dividers = 0;
        let mut out: Vec<Item> = Item::ALL.into_iter().filter(|i| !self.has(*i)).collect();
        out.retain(|i| !i.is_divider() || std::mem::replace(&mut dividers, 1) == 0);
        out
    }

    /// The left and the right as the bar draws them in `room` px: what shows now (`live`), a
    /// divider only between two icons. Too much for a narrow window, the icons nearest the middle
    /// go first, from the wider side, and never the account or Friends: neither has another way in.
    pub fn fit(
        &self,
        room: f32,
        live: impl Fn(Item) -> bool,
        width: impl Fn(Item) -> f32,
    ) -> [Vec<Item>; 2] {
        let shown = |items: &[Item]| items.iter().copied().filter(|i| live(*i)).collect();
        let mut sides = [tidy(shown(&self.left)), tidy(shown(&self.right))];
        loop {
            let wide = |items: &[Item]| items.iter().map(|i| width(*i)).sum::<f32>();
            let (l, r) = (wide(&sides[0]), wide(&sides[1]));
            if l + r <= room {
                return sides;
            }
            let may = |i: &Item| !matches!(i, Account | Friends);
            let goes = |s: usize, items: &[Item]| match s {
                0 => items.iter().rposition(may),
                _ => items.iter().position(may),
            };
            let order = if l > r { [0, 1] } else { [1, 0] };
            let Some((s, at)) = order.into_iter().find_map(|s| Some((s, goes(s, &sides[s])?)))
            else {
                return sides;
            };
            sides[s].remove(at);
            sides[s] = tidy(std::mem::take(&mut sides[s]));
        }
    }
}

/// `items` with a divider only between two icons, never two in a row.
fn tidy(items: Vec<Item>) -> Vec<Item> {
    let (mut out, mut waiting) = (Vec::with_capacity(items.len()), None);
    for item in items {
        if item.is_divider() {
            waiting = waiting.or(Some(item)).filter(|_| !out.is_empty());
        } else {
            out.extend(waiting.take());
            out.push(item);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(_: Item) -> bool {
        true
    }

    #[test]
    fn a_saved_bar_reads_back_and_a_later_versions_icon_shows() {
        let mut bar = Bar::default();
        bar.remove(Theater);
        bar.remove(Search);
        bar.remove(Divider(0));
        bar.put(Go(Link::Home), Side::Left, 1);
        bar.put(Account, Side::Left, 0);
        bar.set_always(LastFm, true);
        bar.set_always(Discord, false);
        assert_eq!(Bar::read(&bar.json()), bar);
        assert_eq!(
            [Discord, LastFm, ListenBrainz].map(|i| bar.always(i)),
            [Some(false), Some(true), None]
        );
        // Saved before ListenBrainz was in the bar: it comes in after Last.fm. A key this version
        // does not know, or one named twice, is dropped.
        let old = json!({ "left": ["back", "back", "warp"], "right": ["lastfm", "mini"],
            "off": ["logo", "forward", "refresh", "discord", "together", "theater"] });
        let bar = Bar::read(&old);
        assert_eq!(bar.left, [Back, Friends]);
        assert_eq!(bar.right, [LastFm, ListenBrainz, Mini, Account]);
        assert!(bar.search);
        assert_eq!(Bar::read(&json!({})), {
            let mut bar = Bar::default();
            bar.left.retain(|i| !i.is_divider());
            bar.right.retain(|i| !i.is_divider());
            bar
        });
    }

    #[test]
    fn what_goes_back_in_goes_where_it_came_from() {
        let mut bar = Bar::default();
        for item in [Forward, Together] {
            bar.remove(item);
            bar.add(item);
        }
        assert_eq!(bar, Bar::default());
        bar.remove(Account);
        assert!(bar.has(Account));
        assert_eq!(bar.missing().iter().filter(|i| i.is_divider()).count(), 1);
        assert!(!bar.missing().contains(&Search));
    }

    #[test]
    fn a_step_crosses_the_middle() {
        let bar = Bar::default();
        assert_eq!(bar.next_to(Friends, true), Some((Side::Right, 0)));
        assert_eq!(bar.next_to(Discord, false), Some((Side::Left, 6)));
        assert_eq!(bar.next_to(Logo, false), None);
        assert_eq!(bar.next_to(Account, true), None);
        assert_eq!(bar.next_to(Search, true), None);
    }

    #[test]
    fn dividers_stand_between_icons_only() {
        let off = |i: Item| !i.is_service();
        let [left, right] = Bar::default().fit(9_000., off, Item::width);
        assert_eq!(left, LEFT);
        assert_eq!(right, [Together, Theater, Mini, Divider(1), Account]);
        assert_eq!(
            tidy(vec![Divider(0), Back, Divider(1), Divider(2), Mini, Divider(3)]),
            [Back, Divider(1), Mini]
        );
    }

    #[test]
    fn a_narrow_window_drops_what_is_nearest_the_middle_and_keeps_account_and_friends() {
        let [_, right] = Bar::default().fit(391., all, Item::width);
        assert_eq!(
            right,
            [LastFm, ListenBrainz, Divider(0), Together, Theater, Mini, Divider(1), Account]
        );
        let [left, right] = Bar::default().fit(10., all, Item::width);
        assert_eq!(left, [Friends]);
        assert_eq!(right, [Account]);
    }

    #[test]
    fn every_item_has_a_key_and_a_name_of_its_own() {
        let keys: std::collections::HashSet<_> = Item::ALL.map(Item::key).into_iter().collect();
        assert_eq!(keys.len(), Item::ALL.len());
        for item in Item::ALL {
            assert!(!item.name().contains('.') || item == LastFm, "{}", item.name());
        }
    }
}
