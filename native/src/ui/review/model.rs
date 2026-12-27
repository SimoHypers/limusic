//! The review page's rules, apart from its drawing so tests can hold them (`review.ts` in the web
//! UI): what an edit changes, which singers it renames, what in a submission is worth a second
//! look, and the queue's bookkeeping.

use std::collections::{BTreeMap, BTreeSet};

use gpui::{px, ListState};
use limusic_core::limusic::{Queue, QueueItem};
use limusic_core::lyrics::LyricLine;

/// A decided row leaves the list at once.
pub(super) fn without(items: &mut Vec<QueueItem>, revision: i64) {
    items.retain(|i| i.revision != revision);
}

/// `row` back in its place when the service refused. The queue is oldest first, which is by
/// revision, so it goes in front of the first newer one. Already there: unchanged.
pub(super) fn restore(items: &mut Vec<QueueItem>, row: QueueItem) {
    if items.iter().any(|i| i.revision == row.revision) {
        return;
    }
    let at = items.iter().position(|i| i.revision > row.revision).unwrap_or(items.len());
    items.insert(at, row);
}

/// `list` told row by row what left and what came in, so it stays where the reviewer scrolled it.
/// `old` and `new` are the rows in the same order.
pub(super) fn relist<T: PartialEq + Copy>(list: &ListState, old: &[T], new: &[T]) {
    let top = list.logical_scroll_top();
    let mut now = old.to_vec();
    for at in (0..old.len()).rev().filter(|at| !new.contains(&old[*at])) {
        now.remove(at);
        list.splice(at..at + 1, 0);
    }
    for (at, row) in new.iter().enumerate() {
        if now.get(at) != Some(row) {
            now.insert(at, *row);
            list.splice(at..at, 1);
        }
    }
    // Only when the two were not in the same order.
    list.splice(new.len()..now.len(), 0);
    list.remeasure();
    // A row put in at the very top would land above what is on screen.
    if top.item_ix == 0 && top.offset_in_item <= px(0.) {
        list.scroll_to(top);
    }
}

/// "3" or "50+": how many are waiting, when only the first pages are known.
pub(super) fn waiting_label(count: usize, more: bool) -> String {
    if more {
        format!("{count}+")
    } else {
        count.to_string()
    }
}

/// The service says the revision is no longer there to decide: another reviewer got to it, or
/// its author replaced it. Putting the row back would show a dead one.
pub(super) fn is_gone(code: &str) -> bool {
    matches!(code, "not_found" | "not_reviewable" | "stale")
}

/// How many versions of `row`'s song wait, counted by the service, or from the rows at hand when it
/// is one from before it counted them. 1 for a reported one, which is live.
pub(super) fn versions(row: &QueueItem, items: &[QueueItem]) -> i64 {
    if row.kind == "reported" {
        return 1;
    }
    let here = items.iter().filter(|i| i.video_id == row.video_id && i.kind != "reported").count();
    row.versions.max(here as i64)
}

/// Still one to decide as the service sent it: pending, or for a reported one, still live. By the
/// queue's row: the revision itself is never "reported", it keeps the kind it was sent as.
pub(super) fn reviewable(row: &QueueItem, status: &str) -> bool {
    status == if row.kind == "reported" { "published" } else { "pending" }
}

/// The first page no longer lists `revision`, though it reaches where it would be.
pub(super) fn left_queue(q: &Queue, revision: i64) -> bool {
    !q.items.iter().any(|i| i.revision == revision) && q.next.is_none_or(|n| revision <= n)
}

/// A refusal or a failure, as a translation key.
pub(super) fn error_key(code: &str) -> &'static str {
    match code {
        "stale" => "review.err_stale",
        code if is_gone(code) => "review.err_gone",
        "unauthorized" => "review.err_signed_out",
        "forbidden" => "review.err_forbidden",
        "banned" => "review.err_banned",
        "rate_limited" => "review.err_rate_limited",
        "invalid" => "review.err_invalid",
        _ => "review.err_unavailable",
    }
}

/// An instrumental break: a timed line with no words and no text.
pub(super) fn is_break(l: &LyricLine) -> bool {
    l.text.trim().is_empty() && l.words.as_ref().is_none_or(|w| w.is_empty())
}

// --- Reasons and notes ----------------------------------------------------------------------------

fn sentences(text: &str) -> Vec<&str> {
    text.split(". ")
        .map(|p| p.trim().trim_end_matches('.').trim())
        .filter(|p| !p.is_empty())
        .collect()
}

/// `text` holds the preset `said` as one of its sentences.
pub(in crate::ui) fn has_sentence(text: &str, said: &str) -> bool {
    let bare = said.trim().trim_end_matches('.');
    sentences(text).contains(&bare)
}

/// A preset reason or note adds its sentence to what is typed, or takes it back when it is
/// already there, so several combine and typing around them is kept.
pub(in crate::ui) fn toggle_sentence(text: &str, said: &str) -> String {
    let bare = said.trim().trim_end_matches('.');
    let parts = sentences(text);
    let mut kept: Vec<&str> = parts.iter().copied().filter(|p| *p != bare).collect();
    if kept.len() == parts.len() {
        kept.push(bare);
    }
    if kept.is_empty() {
        String::new()
    } else {
        format!("{}.", kept.join(". "))
    }
}

// --- What an edit changes -----------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Kind {
    /// The text as it is live now.
    Reworded(String),
    Added,
    Removed,
    /// By how much its start moved, in ms; `None` when only its words moved.
    Retimed(Option<i64>),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Change {
    /// The line's place in the proposed lyric; a removed line's is the place it left, before the
    /// proposed line that now follows it.
    pub at: usize,
    /// The number to show: the proposed line's, or a removed line's in the current lyric.
    pub n: usize,
    pub kind: Kind,
    pub text: String,
}

/// A start that moved less than this is the same start.
const SAME_MS: i64 = 50;

fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn ms(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn words_moved(a: &LyricLine, b: &LyricLine) -> bool {
    let (x, y) = (a.words.as_deref().unwrap_or_default(), b.words.as_deref().unwrap_or_default());
    x.len() != y.len()
        || x.iter().zip(y).any(|(p, q)| {
            (ms(p.start_ms) - ms(q.start_ms)).abs() >= SAME_MS
                || (ms(p.end_ms) - ms(q.end_ms)).abs() >= SAME_MS
        })
}

/// The lines of `proposed` that differ from `current`, in order. Lines are matched by their text
/// (a longest common subsequence), so an added or removed line does not make every line after it
/// look changed; an unmatched line next to an unmatched one is the same line reworded.
// shortcut: a full n*m table (2 MB at the service's 1000-line cap); a banded diff if that grows.
pub(super) fn diff(current: &[LyricLine], proposed: &[LyricLine]) -> Vec<Change> {
    let a: Vec<String> = current.iter().map(|l| norm(&l.text)).collect();
    let b: Vec<String> = proposed.iter().map(|l| norm(&l.text)).collect();
    let (n, m) = (a.len(), b.len());
    let w = m + 1;
    let mut lcs = vec![0u32; (n + 1) * w];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i * w + j] = if a[i] == b[j] {
                lcs[(i + 1) * w + j + 1] + 1
            } else {
                lcs[(i + 1) * w + j].max(lcs[i * w + j + 1])
            };
        }
    }
    let mut out = Vec::new();
    let (mut gone, mut come): (Vec<usize>, Vec<usize>) = (Vec::new(), Vec::new());
    let flush = |gone: &mut Vec<usize>, come: &mut Vec<usize>, at: usize, out: &mut Vec<Change>| {
        let both = gone.len().min(come.len());
        for k in 0..both {
            let (i, j) = (gone[k], come[k]);
            out.push(Change {
                at: j,
                n: j + 1,
                kind: Kind::Reworded(current[i].text.clone()),
                text: proposed[j].text.clone(),
            });
        }
        for &i in &gone[both..] {
            out.push(Change { at, n: i + 1, kind: Kind::Removed, text: current[i].text.clone() });
        }
        for &j in &come[both..] {
            out.push(Change { at: j, n: j + 1, kind: Kind::Added, text: proposed[j].text.clone() });
        }
        gone.clear();
        come.clear();
    };
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            flush(&mut gone, &mut come, j, &mut out);
            let shift = ms(proposed[j].time_ms.unwrap_or(0)) - ms(current[i].time_ms.unwrap_or(0));
            let kind = if shift.abs() >= SAME_MS {
                Some(Kind::Retimed(Some(shift)))
            } else {
                words_moved(&current[i], &proposed[j]).then_some(Kind::Retimed(None))
            };
            if let Some(kind) = kind {
                out.push(Change { at: j, n: j + 1, kind, text: proposed[j].text.clone() });
            }
            i += 1;
            j += 1;
        } else if j < m && (i == n || lcs[i * w + j + 1] >= lcs[(i + 1) * w + j]) {
            come.push(j);
            j += 1;
        } else {
            gone.push(i);
            i += 1;
        }
    }
    flush(&mut gone, &mut come, m, &mut out);
    out
}

/// A singer's name an edit sets (`old` absent), changes, or clears (`name` absent) (#768).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Renamed {
    pub agent: String,
    pub old: Option<String>,
    pub name: Option<String>,
}

/// The singers whose names differ between the two versions, by their number.
pub(super) fn renamed(
    current: &BTreeMap<String, String>,
    proposed: &BTreeMap<String, String>,
) -> Vec<Renamed> {
    let agents: BTreeSet<&String> = current.keys().chain(proposed.keys()).collect();
    let mut out: Vec<Renamed> = agents
        .into_iter()
        .filter(|a| current.get(*a) != proposed.get(*a))
        .map(|a| Renamed {
            agent: a.clone(),
            old: current.get(a).cloned(),
            name: proposed.get(a).cloned(),
        })
        .collect();
    out.sort_by_key(|r| r.agent.get(1..).and_then(|n| n.parse::<u32>().ok()).unwrap_or(0));
    out
}

// --- Worth a look ---------------------------------------------------------------------------------

/// Something in a submission a reviewer would otherwise find by listening to all of it. Each
/// names the line to jump to. Hints, never a verdict: a long intro is sometimes just an intro.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Check {
    /// The first sung line starts this late, with no break marked before it (#895).
    LateStart { line: usize, ms: u64 },
    /// This long without a line after `line`, and no break marked.
    Gap { line: usize, ms: u64 },
    /// A word that ends where it starts.
    Flat { line: usize, word: String },
    /// A line that starts after the song has ended.
    PastEnd { line: usize },
}

impl Check {
    pub(super) fn line(&self) -> usize {
        match self {
            Check::LateStart { line, .. }
            | Check::Gap { line, .. }
            | Check::Flat { line, .. }
            | Check::PastEnd { line } => *line,
        }
    }
}

/// An intro longer than this usually gets a break line of its own.
const LATE_START_MS: u64 = 10_000;
/// A silence longer than this inside the song usually gets a break line.
const GAP_MS: u64 = 15_000;
/// More of one kind than this reads as one note, not a list.
const MAX_EACH: usize = 3;

fn end_of(l: &LyricLine) -> Option<u64> {
    let words = l.words.as_deref().unwrap_or_default();
    words.iter().map(|w| w.end_ms).max().or(l.end_time_ms).or(l.time_ms)
}

/// What deserves a second look in `lines`, against the song's length when known, in line order.
pub(super) fn checks(lines: &[LyricLine], duration_ms: Option<u64>) -> Vec<Check> {
    let mut out = Vec::new();
    let first_sung = lines.iter().position(|l| !is_break(l));
    if let Some(i) = first_sung {
        let starts = lines[i].time_ms.unwrap_or(0);
        if starts >= LATE_START_MS && !lines[..i].iter().any(is_break) {
            out.push(Check::LateStart { line: i, ms: starts });
        }
    }
    // The furthest any sung line reached so far: a background line may end after the next lead.
    let mut reach: Option<(usize, u64)> = None;
    let (mut gaps, mut flats, mut past) = (0, 0, 0);
    for (i, l) in lines.iter().enumerate() {
        if is_break(l) {
            reach = None;
            continue;
        }
        if let (Some((from, end)), Some(start)) = (reach, l.time_ms) {
            if start > end && start - end >= GAP_MS && gaps < MAX_EACH {
                gaps += 1;
                out.push(Check::Gap { line: from, ms: start - end });
            }
        }
        if let Some(e) = end_of(l) {
            if reach.is_none_or(|(_, r)| e >= r) {
                reach = Some((i, e));
            }
        }
        for w in l.words.as_deref().unwrap_or_default() {
            if w.end_ms <= w.start_ms && !w.text.trim().is_empty() && flats < MAX_EACH {
                flats += 1;
                out.push(Check::Flat { line: i, word: w.text.trim().to_owned() });
            }
        }
        if let (Some(d), Some(t)) = (duration_ms, l.time_ms) {
            if t > d && past < MAX_EACH {
                past += 1;
                out.push(Check::PastEnd { line: i });
            }
        }
    }
    out.sort_by_key(Check::line);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{ListAlignment, ListOffset};
    use limusic_core::lyrics::LyricWord;

    fn line(t: u64, text: &str) -> LyricLine {
        let words = text
            .split_whitespace()
            .enumerate()
            .map(|(k, w)| LyricWord {
                text: w.into(),
                start_ms: t + k as u64 * 300,
                end_ms: t + k as u64 * 300 + 250,
                bg: false,
            })
            .collect::<Vec<_>>();
        LyricLine {
            time_ms: Some(t),
            text: text.into(),
            words: (!words.is_empty()).then_some(words),
            ..Default::default()
        }
    }

    fn item(revision: i64) -> QueueItem {
        QueueItem {
            revision,
            video_id: "abcdefghijk".into(),
            title: String::new(),
            artist: String::new(),
            duration: None,
            author: None,
            kind: "new".into(),
            created_at: 0,
            reports: 0,
            reviewing: None,
            versions: 0,
        }
    }

    #[test]
    fn a_refused_row_goes_back_in_order() {
        let mut q = vec![item(1), item(5), item(9)];
        without(&mut q, 5);
        assert_eq!(q.iter().map(|i| i.revision).collect::<Vec<_>>(), [1, 9]);
        restore(&mut q, item(5));
        restore(&mut q, item(5));
        restore(&mut q, item(12));
        assert_eq!(q.iter().map(|i| i.revision).collect::<Vec<_>>(), [1, 5, 9, 12]);
    }

    /// The row at the top of the queue, and how far into it, once `old` became `new`.
    fn top_after(old: &[i64], top: usize, new: &[i64]) -> (Option<i64>, f32) {
        let list = ListState::new(old.len(), ListAlignment::Top, px(600.));
        list.scroll_to(ListOffset {
            item_ix: top,
            offset_in_item: px(if top > 0 { 9. } else { 0. }),
        });
        relist(&list, old, new);
        assert_eq!(list.item_count(), new.len());
        let at = list.logical_scroll_top();
        (new.get(at.item_ix).copied(), at.offset_in_item.into())
    }

    #[test]
    fn the_queue_stays_where_it_was_scrolled() {
        let q = [1, 2, 3, 4, 5, 6];
        assert_eq!(top_after(&q, 2, &[1, 2, 3, 4, 6]), (Some(3), 9.), "decided below the top row");
        assert_eq!(top_after(&q, 2, &[2, 4, 5, 6, 7]), (Some(4), 0.), "the top row itself left");
        assert_eq!(top_after(&q, 3, &[2, 3, 4, 6, 7, 8]), (Some(4), 9.), "a poll: several at once");
        assert_eq!(top_after(&[2, 3], 0, &[1, 2, 3]), (Some(1), 0.), "undone, at the very top");
        assert_eq!(top_after(&[], 0, &[1, 2]), (Some(1), 0.), "the first page");
        assert_eq!(top_after(&[1, 2, 3], 0, &[3, 1]), (Some(3), 0.), "in another order");
    }

    #[test]
    fn queue_rules() {
        assert_eq!(waiting_label(50, true), "50+");
        assert_eq!(waiting_label(3, false), "3");
        let reported = QueueItem { kind: "reported".into(), ..item(1) };
        assert!(reviewable(&reported, "published") && !reviewable(&reported, "reverted"));
        assert!(reviewable(&item(1), "pending") && !reviewable(&item(1), "published"));
        let q = Queue { items: vec![item(3)], next: Some(10) };
        assert!(left_queue(&q, 4), "within the first page and not listed");
        assert!(!left_queue(&q, 3), "still listed");
        assert!(!left_queue(&q, 11), "past the first page: unknown");
        assert_eq!(error_key("stale"), "review.err_stale");
        assert_eq!(error_key("not_reviewable"), "review.err_gone");
        // Two people sent the same song: told by the service, or counted here.
        let other = QueueItem { revision: 9, ..item(1) };
        assert_eq!(versions(&item(1), &[item(1), other.clone()]), 2);
        assert_eq!(versions(&QueueItem { versions: 3, ..item(1) }, &[item(1)]), 3);
        assert_eq!(versions(&item(1), &[item(1)]), 1);
        assert_eq!(versions(&reported, &[reported.clone(), other]), 1, "a live one has no rival");
        assert_eq!(error_key("boom"), "review.err_unavailable");
    }

    #[test]
    fn presets_combine_and_come_back_out() {
        let a = toggle_sentence("", "The timing is off");
        assert_eq!(a, "The timing is off.");
        let b = toggle_sentence(&a, "Some words are wrong");
        assert_eq!(b, "The timing is off. Some words are wrong.");
        assert!(has_sentence(&b, "Some words are wrong") && !has_sentence(&b, "Lines are missing"));
        assert_eq!(toggle_sentence(&b, "The timing is off"), "Some words are wrong.");
        assert_eq!(toggle_sentence("Some words are wrong.", "Some words are wrong"), "");
    }

    #[test]
    fn an_added_line_leaves_the_rest_alone() {
        let cur = vec![line(1000, "one"), line(2000, "two"), line(3000, "three")];
        let new =
            vec![line(1000, "one"), line(1500, "new"), line(2000, "two"), line(3000, "three")];
        assert_eq!(
            diff(&cur, &new),
            vec![Change { at: 1, n: 2, kind: Kind::Added, text: "new".into() }]
        );
    }

    #[test]
    fn reworded_removed_and_retimed() {
        let cur = vec![line(1000, "one"), line(2000, "too"), line(3000, "gone"), line(4000, "end")];
        let new = vec![line(1000, "one"), line(2000, "two"), line(4300, "end")];
        let d = diff(&cur, &new);
        assert_eq!(
            d[0],
            Change { at: 1, n: 2, kind: Kind::Reworded("too".into()), text: "two".into() }
        );
        assert_eq!(d[1], Change { at: 2, n: 3, kind: Kind::Removed, text: "gone".into() });
        assert_eq!(
            d[2],
            Change { at: 2, n: 3, kind: Kind::Retimed(Some(300)), text: "end".into() }
        );
        assert_eq!(d.len(), 3);
    }

    #[test]
    fn a_word_moved_is_a_retime_without_a_shift() {
        let cur = vec![line(1000, "a b")];
        let mut new = cur.clone();
        new[0].words.as_mut().unwrap()[1].end_ms += 200;
        assert_eq!(diff(&cur, &new)[0].kind, Kind::Retimed(None));
        assert!(diff(&cur, &cur).is_empty());
    }

    #[test]
    fn a_line_removed_at_the_end_sits_after_the_last() {
        let cur = vec![line(1000, "a"), line(2000, "b")];
        let new = vec![line(1000, "a")];
        assert_eq!(
            diff(&cur, &new),
            vec![Change { at: 1, n: 2, kind: Kind::Removed, text: "b".into() }]
        );
    }

    #[test]
    fn renamed_singers_by_number() {
        let cur = BTreeMap::from([("v1".into(), "Ana".into()), ("v10".into(), "Zed".into())]);
        let new = BTreeMap::from([
            ("v1".into(), "Ana".into()),
            ("v2".into(), "Bo".into()),
            ("v10".into(), "Zee".into()),
        ]);
        let r = renamed(&cur, &new);
        assert_eq!(r.iter().map(|r| r.agent.as_str()).collect::<Vec<_>>(), ["v2", "v10"]);
        assert_eq!(r[0].old, None);
        assert_eq!(r[1].old.as_deref(), Some("Zed"));
    }

    #[test]
    fn checks_find_a_late_start_a_gap_a_flat_word_and_the_end() {
        let mut lines =
            vec![line(32_000, "hello there"), line(34_000, "again"), line(60_000, "late")];
        lines[1].words.as_mut().unwrap()[0].end_ms = 34_000;
        lines.push(line(200_000, "after"));
        let c = checks(&lines, Some(180_000));
        assert_eq!(
            c,
            vec![
                Check::LateStart { line: 0, ms: 32_000 },
                Check::Flat { line: 1, word: "again".into() },
                Check::Gap { line: 1, ms: 26_000 },
                Check::Gap { line: 2, ms: 139_750 },
                Check::PastEnd { line: 3 },
            ]
        );
    }

    #[test]
    fn a_marked_break_settles_the_intro_and_the_gap() {
        let lines = vec![
            LyricLine { time_ms: Some(0), ..Default::default() },
            line(32_000, "hello"),
            LyricLine { time_ms: Some(33_000), ..Default::default() },
            line(60_000, "late"),
        ];
        assert!(checks(&lines, None).is_empty());
    }
}
