//! The "Hide AI-generated music" predicate: which artists community lists mark as AI.
//!
//! The app downloads the lists (two files from the Limusic lyrics server, see its README) and the
//! user's own corrections, and pushes them in with `InnerTube::set_ai`; this crate only answers
//! "is this row AI". Off is an empty list, which answers [`Ai::Clean`] for everything.
//!
//! Keys are FNV-1a 64 of a channel id as written, or of an artist name through [`norm_name`]. The
//! server computes the same keys; [`key`]'s test vectors are asserted on both sides.

use std::collections::HashSet;

use crate::models::browse::BrowseItem;
use crate::models::metadata::SongItem;

/// What the filter makes of a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ai {
    Clean,
    /// A name match too short to trust on its own ("Aven"): shown, with the AI badge.
    Mark,
    /// Hidden where YouTube picked it, badged where the user saved it.
    Hide,
}

/// One decoded list file: keys to hide and keys to mark, each sorted.
#[derive(Debug, Default, Clone)]
pub struct AiFile {
    pub built_at: u64,
    pub hide: Vec<u64>,
    pub mark: Vec<u64>,
}

impl AiFile {
    /// `LMAI`, format 1, the expected kind (1 channels, 2 names), two reserved bytes, the build
    /// time, the two counts, then both runs of keys. `None` for anything else, so a damaged or
    /// future file is ignored rather than half read.
    pub fn decode(kind: u8, b: &[u8]) -> Option<AiFile> {
        if b.len() < 24 || &b[..4] != b"LMAI" || b[4] != 1 || b[5] != kind {
            return None;
        }
        let u32_at = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
        let (n_hide, n_mark) = (u32_at(16), u32_at(20));
        if b.len() != 24 + 8 * (n_hide + n_mark) {
            return None;
        }
        let mut keys = b[24..].chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap()));
        let mut run = |n: usize| {
            let mut v: Vec<u64> = keys.by_ref().take(n).collect();
            v.sort_unstable();
            v
        };
        let hide = run(n_hide);
        let mark = run(n_mark);
        Some(AiFile { built_at: u64::from_le_bytes(b[8..16].try_into().unwrap()), hide, mark })
    }

    pub fn len(&self) -> usize {
        self.hide.len() + self.mark.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[derive(Debug, Default, Clone)]
pub struct AiList {
    channels: AiFile,
    names: AiFile,
    /// Artists the user marked as AI: channel ids, and names for rows that link none.
    marked_ids: HashSet<String>,
    marked_names: HashSet<String>,
    /// Artists the user said are not AI. Beats every list, for that artist only.
    allowed_ids: HashSet<String>,
    allowed_names: HashSet<String>,
    /// The names of corrections kept by channel id, for rows that link no channel (a queue or
    /// playlist row on this machine): a row that links one is judged by its id alone.
    marked_unlinked: HashSet<String>,
    allowed_unlinked: HashSet<String>,
}

/// FNV-1a, 64 bits.
pub fn key(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, c| (h ^ c as u64).wrapping_mul(0x100_0000_01b3))
}

/// Lowercase, runs of whitespace as one space, trimmed. The server normalizes the same way.
pub fn norm_name(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

impl AiList {
    /// `marked` and `allowed` are `(channel id, name)` pairs, as the app stores them.
    pub fn new(
        channels: AiFile,
        names: AiFile,
        marked: impl IntoIterator<Item = (Option<String>, String)>,
        allowed: impl IntoIterator<Item = (Option<String>, String)>,
    ) -> Self {
        let split = |v: &mut HashSet<String>,
                     n: &mut HashSet<String>,
                     u: &mut HashSet<String>,
                     e: (Option<String>, String)| {
            let name = norm_name(&e.1);
            match e.0.filter(|i| !i.is_empty()) {
                Some(id) => {
                    v.insert(id);
                    if !name.is_empty() {
                        u.insert(name);
                    }
                }
                None => {
                    n.insert(name);
                }
            }
        };
        let mut l = AiList { channels, names, ..Default::default() };
        for e in marked {
            split(&mut l.marked_ids, &mut l.marked_names, &mut l.marked_unlinked, e);
        }
        for e in allowed {
            split(&mut l.allowed_ids, &mut l.allowed_names, &mut l.allowed_unlinked, e);
        }
        l
    }

    pub fn is_empty(&self) -> bool {
        self.channels.is_empty()
            && self.names.is_empty()
            && self.marked_ids.is_empty()
            && self.marked_names.is_empty()
    }

    /// One artist, by its channel id when the row links one and by name either way.
    pub fn artist(&self, id: Option<&str>, name: &str) -> Ai {
        let id = id.filter(|i| !i.is_empty());
        let name = norm_name(name);
        let unlinked = |set: &HashSet<String>| id.is_none() && set.contains(&name);
        if id.is_some_and(|i| self.allowed_ids.contains(i))
            || self.allowed_names.contains(&name)
            || unlinked(&self.allowed_unlinked)
        {
            return Ai::Clean;
        }
        if id.is_some_and(|i| self.marked_ids.contains(i) || has(&self.channels.hide, key(i)))
            || self.marked_names.contains(&name)
            || unlinked(&self.marked_unlinked)
        {
            return Ai::Hide;
        }
        if name.is_empty() {
            return Ai::Clean;
        }
        let k = key(&name);
        if has(&self.names.hide, k) {
            Ai::Hide
        } else if has(&self.names.mark, k) {
            Ai::Mark
        } else {
            Ai::Clean
        }
    }

    /// The strongest verdict over the song's credited artists. Separator runs (" & ", ", ")
    /// carry no id and are no name on any list, so they come out clean.
    pub fn song(&self, s: &SongItem) -> Ai {
        if self.is_empty() {
            return Ai::Clean;
        }
        if s.artist_runs.is_empty() {
            return self.artist(s.artist_id.as_deref(), &s.artists);
        }
        s.artist_runs
            .iter()
            .map(|r| self.artist(r.id.as_deref(), &r.text))
            .max()
            .unwrap_or(Ai::Clean)
    }

    /// An artist card by its own id and title; any other card by its credited artists. The
    /// subtitle is never read: on album and playlist cards it is a composed line.
    pub fn card(&self, c: &BrowseItem) -> Ai {
        if self.is_empty() {
            return Ai::Clean;
        }
        if c.kind == "artist" {
            return self.artist(Some(&c.id), &c.title);
        }
        c.artist_runs
            .iter()
            .map(|r| self.artist(r.id.as_deref(), &r.text))
            .max()
            .unwrap_or(Ai::Clean)
    }

    /// Entries in the two downloaded files, and the newer build time, for the settings line.
    pub fn stats(&self) -> (usize, u64) {
        (self.channels.len() + self.names.len(), self.channels.built_at.max(self.names.built_at))
    }
}

fn has(sorted: &[u64], k: u64) -> bool {
    sorted.binary_search(&k).is_ok()
}

/// Drop what the filter hides, always keeping `keep` (the song a radio was started from, or the
/// one playing: the user picked it).
pub fn retain_songs(items: &mut Vec<SongItem>, ai: &AiList, keep: Option<&str>) {
    if ai.is_empty() {
        return;
    }
    items.retain(|i| Some(i.video_id.as_str()) == keep || ai.song(i) != Ai::Hide);
}

pub fn retain_cards(items: &mut Vec<BrowseItem>, ai: &AiList) {
    if ai.is_empty() {
        return;
    }
    items.retain(|i| ai.card(i) != Ai::Hide);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::metadata::ArtistRun;

    const REAL: &str = "UCrealrealrealrealrealre";
    const SLOP: &str = "UCslopslopslopslopslopsl";

    fn run(text: &str, id: Option<&str>) -> ArtistRun {
        ArtistRun { text: text.into(), id: id.map(str::to_owned) }
    }

    fn song(id: &str, runs: Vec<ArtistRun>) -> SongItem {
        SongItem {
            video_id: id.into(),
            artists: runs.iter().map(|r| r.text.clone()).collect(),
            artist_id: runs.iter().find_map(|r| r.id.clone()),
            artist_runs: runs,
            ..Default::default()
        }
    }

    fn lists() -> AiList {
        AiList::new(
            AiFile { built_at: 5, hide: vec![key(SLOP)], mark: vec![] },
            AiFile {
                built_at: 9,
                hide: {
                    let mut v = vec![key("cara bloom"), key("velvet sundown")];
                    v.sort_unstable();
                    v
                },
                mark: vec![key("aven")],
            },
            [],
            [],
        )
    }

    #[test]
    fn key_matches_the_servers_test_vectors() {
        assert_eq!(key(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(key("a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(key(&norm_name("  Velvet   SUNDOWN ")), key("velvet sundown"));
    }

    #[test]
    fn off_is_clean_everywhere() {
        let ai = AiList::default();
        assert_eq!(ai.song(&song("v", vec![run("Slop", Some(SLOP))])), Ai::Clean);
    }

    #[test]
    fn a_listed_channel_hides_whatever_it_is_called_now() {
        assert_eq!(lists().song(&song("v", vec![run("Renamed", Some(SLOP))])), Ai::Hide);
        assert_eq!(lists().song(&song("v", vec![run("Real", Some(REAL))])), Ai::Clean);
    }

    #[test]
    fn names_hide_or_only_mark_when_short() {
        let ai = lists();
        assert_eq!(ai.song(&song("v", vec![run("Cara  BLOOM", Some(REAL))])), Ai::Hide);
        assert_eq!(ai.song(&song("v", vec![run("Aven", Some(REAL))])), Ai::Mark);
    }

    #[test]
    fn a_collab_takes_the_strongest_artist() {
        let s = song("v", vec![run("Real", Some(REAL)), run(" & ", None), run("x", Some(SLOP))]);
        assert_eq!(lists().song(&s), Ai::Hide);
    }

    #[test]
    fn not_ai_beats_every_list_for_that_artist_only() {
        let ai = AiList::new(
            lists().channels,
            lists().names,
            [],
            [(Some(SLOP.to_owned()), "Slop".to_owned()), (None, "Cara Bloom".to_owned())],
        );
        assert_eq!(ai.song(&song("v", vec![run("Slop", Some(SLOP))])), Ai::Clean);
        assert_eq!(ai.song(&song("v", vec![run("cara bloom", None)])), Ai::Clean);
        assert_eq!(ai.song(&song("v", vec![run("Velvet Sundown", None)])), Ai::Hide);
    }

    #[test]
    fn a_correction_by_channel_reaches_rows_that_link_none_by_its_name() {
        let ai = AiList::new(
            lists().channels,
            lists().names,
            [(Some(REAL.to_owned()), "Real".to_owned())],
            [(Some("UCcara".to_owned()), "Cara Bloom".to_owned())],
        );
        let bare = |artists: &str| SongItem { artists: artists.into(), ..Default::default() };
        assert_eq!(ai.song(&bare("Real")), Ai::Hide, "marked, no channel on the row");
        assert_eq!(ai.song(&bare("Cara Bloom")), Ai::Clean, "not AI, no channel on the row");
        let other = song("v", vec![run("Real", Some("UCsomeoneelse"))]);
        assert_eq!(ai.song(&other), Ai::Clean, "a row with another channel keeps its own id");
    }

    #[test]
    fn marked_by_the_user_hides_with_no_list_downloaded() {
        let ai = AiList::new(
            AiFile::default(),
            AiFile::default(),
            [(Some(REAL.to_owned()), "Real".to_owned())],
            [],
        );
        assert_eq!(ai.song(&song("v", vec![run("Real", Some(REAL))])), Ai::Hide);
    }

    #[test]
    fn an_artist_card_is_judged_by_its_own_id() {
        let c = BrowseItem {
            kind: "artist",
            id: SLOP.into(),
            title: "Whatever".into(),
            subtitle: Some("Cara Bloom".into()),
            thumbnail: None,
            duration: None,
            album_id: None,
            artist_runs: vec![],
            play_count: None,
            is_video: false,
            is_upload: false,
            explicit: false,
            avatar: None,
        };
        assert_eq!(lists().card(&c), Ai::Hide);
        let album = BrowseItem { kind: "album", id: "MPRE1".into(), ..c };
        assert_eq!(lists().card(&album), Ai::Clean, "the subtitle is never matched");
    }

    #[test]
    fn retain_keeps_the_seed() {
        let mut items = vec![
            song("seed", vec![run("Slop", Some(SLOP))]),
            song("next", vec![run("Slop", Some(SLOP))]),
            song("ok", vec![run("Real", Some(REAL))]),
        ];
        retain_songs(&mut items, &lists(), Some("seed"));
        let ids: Vec<_> = items.iter().map(|i| i.video_id.as_str()).collect();
        assert_eq!(ids, ["seed", "ok"]);
    }

    #[test]
    fn decode_reads_the_servers_layout_and_refuses_the_wrong_kind() {
        let mut b = b"LMAI\x01\x02\x00\x00".to_vec();
        b.extend_from_slice(&7u64.to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&3u64.to_le_bytes());
        b.extend_from_slice(&4u64.to_le_bytes());
        let f = AiFile::decode(2, &b).unwrap();
        assert_eq!((f.built_at, f.hide, f.mark), (7, vec![3], vec![4]));
        assert!(AiFile::decode(1, &b).is_none());
        assert!(AiFile::decode(2, &b[..30]).is_none());
    }
}
