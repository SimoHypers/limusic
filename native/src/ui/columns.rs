//! The optional columns of a playlist or album track list (`ui/src/lib/trackcolumns.ts`,
//! `TrackColumns.svelte`): which there are, which a list can fill, which fit its width, and the
//! choice, one for every list.
//!
//! Only what the rows really carry is offered: a column every row would leave blank is worse than
//! none. The row lays out the same way as the header over it (`tracks::row_face`), so each label
//! sits over its cells without a grid: number, art and title take 4 parts of what is left, the
//! album 3, the other cells a fixed width, and the length and ⋯ end every row in a fixed slot.

use gpui::{App, Global};
use innertube::SongItem;

use crate::i18n::t;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Col {
    Album,
    Added,
    By,
    Plays,
    Mine,
    Duration,
}

/// The picker's order, which is also the cells' left to right. Duration stays last, by the ⋯.
pub(super) const COLUMNS: [Col; 6] =
    [Col::Album, Col::Added, Col::By, Col::Plays, Col::Mine, Col::Duration];

impl Col {
    pub fn label(self) -> String {
        t(match self {
            Col::Album => "columns.album",
            Col::Added => "columns.added",
            Col::By => "columns.by",
            Col::Plays => "columns.plays",
            Col::Mine => "columns.mine",
            Col::Duration => "columns.duration",
        })
    }

    /// The name kept in the settings, the web's spelling.
    fn name(self) -> &'static str {
        match self {
            Col::Album => "album",
            Col::Added => "added",
            Col::By => "by",
            Col::Plays => "plays",
            Col::Mine => "mine",
            Col::Duration => "duration",
        }
    }

    /// The narrowest list, in px, it still shows in (32, 40, 44 and 52rem): they keep the title
    /// readable with every column on, and give way in the order the columns matter.
    fn min_px(self) -> f32 {
        match self {
            Col::By => 512.,
            Col::Album => 640.,
            Col::Mine => 704.,
            Col::Added => 832.,
            Col::Plays | Col::Duration => 0.,
        }
    }

    /// A fixed cell's width (`CELL`); the album shares what is left with the title.
    pub fn width(self) -> f32 {
        match self {
            Col::Added => 112.,
            Col::By | Col::Mine => 64.,
            Col::Plays => 56.,
            Col::Album | Col::Duration => 0.,
        }
    }
}

/// A set of columns. `Copy`, so a row's options carry it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Set(u8);

impl Set {
    fn of(cols: impl IntoIterator<Item = Col>) -> Set {
        Set(cols.into_iter().fold(0, |m, c| m | 1 << c as u8))
    }

    pub fn has(self, c: Col) -> bool {
        self.0 & 1 << c as u8 != 0
    }

    pub fn iter(self) -> impl Iterator<Item = Col> {
        COLUMNS.into_iter().filter(move |&c| self.has(c))
    }

    pub fn and(self, other: Set) -> Set {
        Set(self.0 & other.0)
    }

    fn flip(self, c: Col) -> Set {
        Set(self.0 ^ 1 << c as u8)
    }
}

/// A fresh install: Added by and Plays keep what the rows always showed; Your plays is opt-in.
const DEFAULT: Set = Set(0b10_1111);

/// The columns this list can fill. An album page leaves Album out (every row would repeat the
/// title above it), and a collaborative playlist Date added: the value it reads is what "Top
/// voted" sorts by, only ever checked to be the add time where nobody votes.
pub(super) fn available(items: &[SongItem], album_page: bool, collaborative: bool) -> Set {
    Set::of(COLUMNS.into_iter().filter(|c| match c {
        Col::Album => !album_page && items.iter().any(|i| i.album.is_some()),
        Col::Added => !collaborative && items.iter().any(|i| i.added_at.is_some()),
        Col::By => items.iter().any(|i| !i.added_by_avatars.is_empty()),
        Col::Plays => items.iter().any(|i| i.play_count.is_some()),
        // Your plays is this device's history, and every row has a length.
        Col::Mine | Col::Duration => true,
    }))
}

/// The columns that fit a list `px` wide.
pub(super) fn fit(set: Set, px: f32) -> Set {
    Set::of(set.iter().filter(|c| px >= c.min_px()))
}

/// A stored choice, read back defensively: an unknown name is dropped, the order is ours.
fn parse(raw: Option<&str>) -> Set {
    let names = raw.and_then(|r| serde_json::from_str::<Vec<String>>(r).ok());
    names.map_or(DEFAULT, |n| {
        Set::of(COLUMNS.into_iter().filter(|c| n.iter().any(|x| x == c.name())))
    })
}

/// The choice, one set for every list (like Spotify's). Native's own key (D5): the Tauri app keeps
/// its choice in the webview's storage.
const KEY: &str = "native_track_columns";

struct Chosen(Set);
impl Global for Chosen {}

/// The columns chosen, read from the settings the first time.
pub(super) fn chosen(cx: &mut App) -> Set {
    if let Some(c) = cx.try_global::<Chosen>() {
        return c.0;
    }
    let set = parse(super::nav::state(cx).db.get_setting(KEY).as_deref());
    cx.set_global(Chosen(set));
    set
}

/// Turn a column on or off, for every list, and keep it.
pub(super) fn toggle(c: Col, cx: &mut App) {
    let set = chosen(cx).flip(c);
    cx.set_global(Chosen(set));
    let names: Vec<&str> = set.iter().map(Col::name).collect();
    super::nav::state(cx).db.set_setting(KEY, &serde_json::json!(names).to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_offers_only_what_its_rows_fill() {
        let song = SongItem { album: Some("A".into()), ..Default::default() };
        let all = available(&[song.clone()], false, false);
        assert_eq!(all.iter().collect::<Vec<_>>(), [Col::Album, Col::Mine, Col::Duration]);
        assert!(!available(&[song], true, false).has(Col::Album));
        let dated = SongItem { added_at: Some(1), ..Default::default() };
        assert!(available(&[dated.clone()], false, false).has(Col::Added));
        assert!(!available(&[dated], false, true).has(Col::Added));
    }

    #[test]
    fn columns_give_way_as_the_list_narrows() {
        let all = Set::of(COLUMNS);
        assert_eq!(fit(all, 900.), all);
        let narrow = fit(all, 650.).iter().collect::<Vec<_>>();
        assert_eq!(narrow, [Col::Album, Col::By, Col::Plays, Col::Duration]);
        assert_eq!(fit(all, 400.).iter().collect::<Vec<_>>(), [Col::Plays, Col::Duration]);
    }

    #[test]
    fn a_stored_choice_reads_back_and_a_broken_one_is_the_default() {
        assert_eq!(DEFAULT, Set::of([Col::Album, Col::Added, Col::By, Col::Plays, Col::Duration]));
        assert_eq!(parse(Some(r#"["mine","nope","album"]"#)), Set::of([Col::Album, Col::Mine]));
        assert_eq!(parse(Some("[]")), Set::default());
        assert_eq!(parse(Some("{")), DEFAULT);
        assert_eq!(parse(None), DEFAULT);
        assert_eq!(DEFAULT.flip(Col::Mine).flip(Col::Mine), DEFAULT);
    }
}
