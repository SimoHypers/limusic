//! The lyric editor's rules (`lyricsedit.ts` in the web UI), with nothing of GPUI in them so each
//! is tested: words from a line, timings kept through a text edit, a tap stamped from the clock,
//! the loop, dragging or moving a word, copying a line's timing, drafts, and the lines that go out.
//!
//! Past the web's (D39): an edit keeps the timing of every word it leaves standing, a split word
//! shares its time by letters and only new words wait for taps (Discussions #966); a word block
//! moves whole (#959); a run of lines' timing is copied onto another (#864, #959).

use std::collections::BTreeMap;
use std::sync::Arc;

use limusic_core::lyrics::{LyricLine, LyricWord};
use serde_json::{json, Value};

pub type Ms = u64;

/// One word, or one part of a word tapped on its own ("danc" + "ing"). `text` ends in a space when
/// one follows it in the line, the way every word-timed provider sends it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Word {
    pub text: String,
    pub start: Option<Ms>,
    pub end: Option<Ms>,
    pub bg: bool,
}

impl Word {
    pub fn new(text: impl Into<String>) -> Self {
        Word { text: text.into(), ..Default::default() }
    }

    pub fn timed(&self) -> bool {
        self.start.is_some() && self.end.is_some()
    }

    pub fn label(&self) -> &str {
        self.text.trim()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    /// Stable across edits: what a late tap and the list's rows are matched by.
    pub id: u32,
    pub words: Vec<Word>,
    /// Start and end in ms when known: from the source, the line pass, or its words.
    pub time: Option<Ms>,
    pub end: Option<Ms>,
    /// `v1`, `v2`, ... or `v1000` for everyone.
    pub agent: Option<String>,
    /// An instrumental break: no words, a start only.
    pub gap: bool,
    /// The line as loaded, sent exactly as it came while `dirty` is unset.
    pub orig: Option<Arc<LyricLine>>,
    pub dirty: bool,
}

// --- Words --------------------------------------------------------------------------------------

/// Scripts written without spaces between words: kana, Han, Thai, Lao, Myanmar, Khmer.
fn unspaced(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF
        | 0x0E00..=0x0EFF | 0x1000..=0x109F | 0x1780..=0x17FF)
}

/// Every word but the last gets its trailing space.
fn spaced(tokens: Vec<Vec<String>>) -> Vec<String> {
    let n = tokens.len();
    let mut out = Vec::new();
    for (i, parts) in tokens.into_iter().enumerate() {
        let k = parts.len();
        for (j, p) in parts.into_iter().enumerate() {
            out.push(if j + 1 == k && i + 1 < n { format!("{p} ") } else { p });
        }
    }
    out
}

/// A dash standing alone, which nobody sings.
fn dash(token: &str) -> bool {
    !token.is_empty() && token.chars().all(|c| matches!(c, '-' | '\u{2010}'..='\u{2015}'))
}

/// Tokens cut at spaces, each in its parts, with a dash on its own kept on the word before it (on
/// the one after at the start of a line): it is part of the text and never a word to tap (#831).
fn undashed(tokens: Vec<Vec<String>>) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    let mut lead = String::new();
    for mut parts in tokens {
        let alone = matches!(&parts[..], [p] if dash(p));
        match out.last_mut().and_then(|t| t.last_mut()) {
            Some(word) if alone => *word = format!("{word} {}", parts[0]),
            None if alone => lead += &format!("{} ", parts[0]),
            _ => {
                parts[0].insert_str(0, &std::mem::take(&mut lead));
                out.push(parts);
            }
        }
    }
    // Nothing but dashes: the line keeps them, as the one thing in it.
    if !lead.is_empty() {
        out.push(vec![lead.trim().to_owned()]);
    }
    out
}

/// The same for words that came timed, by the same rule, so an edit of the line matches the words one
/// for one. A dash's time goes to the word before it; one at the start leaves the word its own.
fn undash(words: &[Word]) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::new();
    let mut lead = String::new();
    for (k, w) in words.iter().enumerate() {
        let ends = |w: Option<&Word>| w.is_none_or(|w| w.text.ends_with(' '));
        let before = k.checked_sub(1).map(|j| &words[j]);
        // A part of a split word is no token of its own.
        let alone = dash(w.label()) && ends(before) && (k + 1 == words.len() || ends(Some(w)));
        match out.last_mut() {
            Some(p) if alone => {
                p.text += &w.text;
                if p.timed() {
                    p.end = p.end.max(w.end);
                }
            }
            None if alone => lead += &w.text,
            _ => {
                let text = std::mem::take(&mut lead) + &w.text;
                out.push(Word { text, ..w.clone() });
            }
        }
    }
    // Nothing but dashes: as they were.
    if lead.is_empty() {
        out
    } else {
        words.to_vec()
    }
}

/// The text field as words: a space ends a word, a `|` splits one into parts tapped apart.
/// shortcut: a lyric cannot hold a literal `|`; pick another mark if one ever needs to.
pub fn parse_field(text: &str) -> Vec<String> {
    spaced(undashed(
        text.split_whitespace()
            .map(|t| t.split('|').filter(|p| !p.is_empty()).map(str::to_owned).collect::<Vec<_>>())
            .filter(|p| !p.is_empty())
            .collect(),
    ))
}

/// Words as the text field shows them: the reverse of [`parse_field`].
pub fn field_text(words: &[Word]) -> String {
    let n = words.len();
    let joined: String = words
        .iter()
        .enumerate()
        .map(|(i, w)| {
            if w.text.ends_with(char::is_whitespace) || i + 1 == n {
                w.text.clone()
            } else {
                format!("{}|", w.text)
            }
        })
        .collect();
    joined.trim().to_owned()
}

/// A line of text as words: a space ends a word, and a run in a script with no spaces is cut by
/// core's word breaker.
pub fn auto_split(text: &str) -> Vec<String> {
    spaced(undashed(
        text.split_whitespace()
            .map(|t| {
                if t.chars().any(unspaced) {
                    limusic_core::romanize::editor_words(t)
                } else {
                    vec![t.to_owned()]
                }
            })
            .filter(|parts| !parts.is_empty())
            .collect(),
    ))
}

/// The reading the line was loaded with, while its text is still the one it reads.
pub fn own_reading(l: &Line) -> Option<String> {
    let o = l.orig.as_ref().filter(|o| collapse(&o.text) == collapse(&line_text(l)))?;
    o.romanized.clone()
}

/// The line as sung.
pub fn line_text(line: &Line) -> String {
    line.words.iter().map(|w| w.text.as_str()).collect::<String>().trim().to_owned()
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A provider's words with the trailing spaces put back where the line's own text has them.
fn words_of(line: &LyricLine) -> Vec<Word> {
    let src = line.words.as_deref().unwrap_or(&[]);
    let text = &line.text;
    let joined: String = src.iter().map(|w| w.text.as_str()).collect();
    let fix = collapse(&joined) != collapse(text);
    let mut at = 0;
    src.iter()
        .enumerate()
        .map(|(i, w)| {
            let mut t = w.text.clone();
            let bare = w.text.trim();
            if fix && !bare.is_empty() {
                if let Some(hit) = text[at..].find(bare) {
                    at += hit + bare.len();
                    let space = text[at..].starts_with(char::is_whitespace);
                    t = if space && i + 1 < src.len() { format!("{bare} ") } else { bare.into() };
                }
            }
            Word { text: t, start: Some(w.start_ms), end: Some(w.end_ms), bg: w.bg }
        })
        .collect()
}

// --- Starting points ----------------------------------------------------------------------------

/// Lyrics from any source as editor lines. Words keep their timings; a line without any is split
/// to be tapped. Blank untimed lines (stanza breaks) are dropped, timed ones are breaks.
pub fn from_lyrics(lines: &[LyricLine]) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    for l in lines {
        let timed = l.words.as_ref().is_some_and(|w| !w.is_empty());
        if !timed && l.text.trim().is_empty() && l.time_ms.is_none() {
            continue;
        }
        let words = if timed {
            words_of(l)
        } else {
            auto_split(&l.text).into_iter().map(Word::new).collect()
        };
        let first = l.words.as_ref().and_then(|w| w.first()).map(|w| w.start_ms);
        out.push(Line {
            id: out.len() as u32 + 1,
            words,
            time: l.time_ms.or(first),
            end: l.end_time_ms,
            agent: l.agent.clone(),
            gap: !timed && l.text.trim().is_empty(),
            orig: Some(Arc::new(l.clone())),
            dirty: false,
        });
    }
    out
}

/// Pasted plain text: one line each, blank ones dropped.
pub fn from_text(text: &str) -> Vec<Line> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .enumerate()
        .map(|(i, l)| Line {
            id: i as u32 + 1,
            words: auto_split(l).into_iter().map(Word::new).collect(),
            ..Default::default()
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Words,
    Synced,
    Plain,
}

impl Kind {
    /// Its pill's word, as the source picker says it.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Words => "lyrics.kind_words",
            Kind::Synced => "lyrics.kind_synced",
            Kind::Plain => "lyrics.kind_plain",
        }
    }
}

pub fn kind_of(lines: &[Line]) -> Kind {
    let sung: Vec<&Line> = lines.iter().filter(|l| !l.words.is_empty()).collect();
    if !sung.is_empty() && sung.iter().all(|l| words_timed(l)) {
        Kind::Words
    } else if sung.iter().any(|l| l.time.is_some()) {
        Kind::Synced
    } else {
        Kind::Plain
    }
}

// --- Text edits ---------------------------------------------------------------------------------

pub fn words_timed(line: &Line) -> bool {
    !line.words.is_empty() && line.words.iter().all(Word::timed)
}

fn norm(s: &str) -> String {
    s.trim().to_lowercase()
}

fn squash(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect()
}

/// `texts` as the line's words, every timing the edit leaves meaningful kept (#966). As many words
/// as before keep theirs one for one (a typo fix); otherwise the words are matched by their text,
/// and between two matched words the same letters cut another way (a split "hel|lo", a merge)
/// share the old time by letters, while anything else is new and waits for a tap.
fn reword(old: &[Word], texts: &[String]) -> Vec<Word> {
    let (n, m) = (old.len(), texts.len());
    // A line far longer than any sung one would make the table below gigabytes: treat it whole.
    if n.saturating_mul(m) > 4_000_000 {
        let mut out = Vec::with_capacity(m);
        fill_gap(old, texts, false, &mut out);
        return out;
    }
    let same = |i: usize, j: usize| norm(&old[i].text) == norm(&texts[j]);
    let mut dp = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] =
                if same(i, j) { dp[i + 1][j + 1] + 1 } else { dp[i + 1][j].max(dp[i][j + 1]) };
        }
    }
    let mut anchors = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if same(i, j) {
            anchors.push((i, j));
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    anchors.push((n, m));
    let mut out = Vec::with_capacity(m);
    let (mut oi, mut nj) = (0, 0);
    for (ai, aj) in anchors {
        let next_bg = old.get(ai).is_some_and(|w| w.bg);
        let prev_bg = out.last().is_some_and(|w: &Word| w.bg);
        fill_gap(&old[oi..ai], &texts[nj..aj], prev_bg && next_bg, &mut out);
        if ai < n {
            out.push(Word { text: texts[aj].clone(), ..old[ai].clone() });
        }
        oi = ai + 1;
        nj = aj + 1;
    }
    out
}

/// Old words `o` written as `t` between two words that stayed.
fn fill_gap(o: &[Word], t: &[String], bg_between: bool, out: &mut Vec<Word>) {
    if t.is_empty() {
        return;
    }
    let bg = if o.is_empty() { bg_between } else { o.iter().all(|w| w.bg) };
    let letters = |s: &str| s.chars().filter(|c| !c.is_whitespace()).count().max(1);
    let same_letters = !o.is_empty()
        && o.iter().map(|w| squash(&w.text)).collect::<String>()
            == t.iter().map(|s| squash(s)).collect::<String>();
    if same_letters && o.iter().all(Word::timed) {
        let a = o.iter().filter_map(|w| w.start).min().unwrap_or(0);
        let b = o.iter().filter_map(|w| w.end).max().unwrap_or(a).max(a);
        let total: usize = t.iter().map(|s| letters(s)).sum();
        let at = |n: usize| a + ((b - a) as u128 * n as u128 / total as u128) as Ms;
        let mut acc = 0;
        for s in t {
            let from = at(acc);
            acc += letters(s);
            out.push(Word { text: s.clone(), start: Some(from), end: Some(at(acc)), bg });
        }
    } else if o.len() == t.len() {
        out.extend(o.iter().zip(t).map(|(w, s)| Word { text: s.clone(), ..w.clone() }));
    } else {
        out.extend(t.iter().map(|s| Word { text: s.clone(), bg, ..Default::default() }));
    }
}

/// The line with its text field edited; `None` when nothing changed.
pub fn set_line_text(line: &Line, field: &str) -> Option<Line> {
    // The field closed as it was opened: a line that came with a dash timed on its own keeps it.
    if collapse(field) == field_text(&line.words) {
        return None;
    }
    with_texts(line, parse_field(field))
}

fn with_texts(line: &Line, texts: Vec<String>) -> Option<Line> {
    if texts.len() == line.words.len() && texts.iter().zip(&line.words).all(|(t, w)| *t == w.text) {
        return None;
    }
    let words = reword(&undash(&line.words), &texts);
    // Text typed into a break makes it a line like any other.
    let gap = line.gap && words.is_empty();
    Some(Line { words, gap, dirty: true, ..line.clone() })
}

/// The line split into words again by [`auto_split`], hand-made parts dropped.
pub fn resplit_line(line: &Line) -> Option<Line> {
    with_texts(line, auto_split(&line_text(line)))
}

/// Split at `caret`, a byte offset into the text field. Every timing stays; a caret inside a word
/// shares that word's time between its halves.
pub fn split_line(line: &Line, field: &str, caret: usize, new_id: u32) -> Option<(Line, Line)> {
    let mut caret = caret.min(field.len());
    while !field.is_char_boundary(caret) {
        caret -= 1;
    }
    let (l, r) = field.split_at(caret);
    let (mut texts, right) = (parse_field(l), parse_field(r));
    let n = texts.len();
    if n == 0 || right.is_empty() {
        return None;
    }
    let last = texts[n - 1].trim_end().to_owned();
    texts[n - 1] = format!("{last} ");
    texts.extend(right);
    let words = reword(&undash(&line.words), &texts);
    let mut a = words[..n].to_vec();
    let b = words[n..].to_vec();
    a[n - 1].text = a[n - 1].text.trim_end().to_owned();
    let first = Line {
        id: line.id,
        time: line.time,
        end: a[n - 1].end,
        words: a,
        agent: line.agent.clone(),
        dirty: true,
        ..Default::default()
    };
    let second = Line {
        id: new_id,
        time: b.iter().filter_map(|w| w.start).min(),
        end: line.end,
        words: b,
        agent: line.agent.clone(),
        dirty: true,
        ..Default::default()
    };
    Some((first, second))
}

/// Two lines as one, in that order, every timing kept.
pub fn join_lines(a: &Line, b: &Line) -> Line {
    let mut words = a.words.clone();
    if let Some(last) = words.last_mut().filter(|_| !b.words.is_empty()) {
        if !last.text.ends_with(char::is_whitespace) {
            last.text.push(' ');
        }
    }
    words.extend(b.words.iter().cloned());
    Line {
        id: a.id,
        gap: words.is_empty() && (a.gap || b.gap),
        words,
        time: a.time.or(b.time),
        end: b.end.or(a.end),
        agent: a.agent.clone().or_else(|| b.agent.clone()),
        orig: None,
        dirty: true,
    }
}

/// The line with no timing left: its words wait for taps again (#874). Its start stays, so the
/// loop still plays it.
pub fn clear_timing(line: &Line) -> Line {
    let words = line.words.iter().map(|w| Word { start: None, end: None, ..w.clone() }).collect();
    Line { words, end: None, dirty: true, ..line.clone() }
}

// --- Breaks and singers -------------------------------------------------------------------------

/// Where a line's singing ends, once every word is timed.
pub fn line_end(line: &Line) -> Option<Ms> {
    words_timed(line).then(|| {
        line.words.iter().filter_map(|w| w.end).max().unwrap_or(0).max(line.end.unwrap_or(0))
    })
}

/// A new instrumental break. With no `time` it waits for a tap.
pub fn gap_line(id: u32, time: Option<Ms>) -> Line {
    Line { id, gap: true, time, dirty: true, ..Default::default() }
}

/// Singer ids the service takes: `v` and 1 to 4 digits.
pub fn valid_agent(a: &str) -> bool {
    a.len() >= 2 && a.len() <= 5 && a.starts_with('v') && a[1..].bytes().all(|b| b.is_ascii_digit())
}

fn agent_n(a: &str) -> u32 {
    a.get(1..).and_then(|n| n.parse().ok()).unwrap_or(u32::MAX)
}

/// The longest name the service takes, in bytes: room for a singer and the role they sing (#909).
pub const MAX_NAME_BYTES: usize = 100;

/// A typed name as the service keeps it: one line, single-spaced, trimmed.
pub fn clean_name(s: &str) -> String {
    s.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The song's artists in order, from its artist line cut at commas and ampersands.
pub fn artist_names(artists: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for a in artists.split(',').flat_map(|p| p.split(" & ")).map(clean_name) {
        if !a.is_empty() && !out.contains(&a) {
            out.push(a);
        }
    }
    out
}

/// The singers the lines name, by number; `v1000` (everyone) is not one.
pub fn singers_of(lines: &[Line]) -> Vec<String> {
    let mut out: Vec<String> = lines
        .iter()
        .filter_map(|l| l.agent.clone())
        .filter(|a| valid_agent(a) && a != "v1000")
        .collect();
    out.sort_by_key(|a| agent_n(a));
    out.dedup();
    out
}

/// The singers the Singer menu offers (#909): 1 and 2, any other the lyric names, and `kept`
/// (singers already offered or named), so moving a singer's last line away never drops them.
pub fn agents<'a>(lines: &[Line], kept: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    let mut out = singers_of(lines);
    out.extend(["v1".to_string(), "v2".to_string()]);
    out.extend(kept.into_iter().filter(|a| valid_agent(a) && *a != "v1000").cloned());
    out.sort_by_key(|a| agent_n(a));
    out.dedup();
    out
}

pub type Singers = BTreeMap<String, String>;

/// Names for singers from the song's artists, Singer 1 the first: none for a single artist.
pub fn names_from_artists(singers: &[String], artists: &[String]) -> Singers {
    if artists.len() < 2 {
        return Singers::new();
    }
    singers
        .iter()
        .filter_map(|a| {
            let name = artists.get(agent_n(a).checked_sub(1)? as usize)?;
            (name.len() <= MAX_NAME_BYTES).then(|| (a.clone(), name.clone()))
        })
        .collect()
}

/// The names to send with `lines`: one for each singer a line has.
pub fn build_singers(names: &Singers, lines: &[LyricLine]) -> Singers {
    names
        .iter()
        .filter(|(a, _)| lines.iter().any(|l| l.agent.as_deref() == Some(a.as_str())))
        .map(|(a, n)| (a.clone(), clean_name(n)))
        .filter(|(_, n)| !n.is_empty())
        .collect()
}

pub fn set_agent(line: &Line, agent: Option<&str>) -> Option<Line> {
    (line.agent.as_deref() != agent).then(|| Line {
        agent: agent.map(str::to_owned),
        dirty: true,
        ..line.clone()
    })
}

pub fn toggle_bg(line: &Line, k: usize) -> Line {
    let mut out = Line { dirty: true, ..line.clone() };
    if let Some(w) = out.words.get_mut(k) {
        w.bg = !w.bg;
    }
    out
}

// --- The clock ----------------------------------------------------------------------------------

/// `AppState::playback_clock`'s answer: a position read from mpv and when (Unix ms).
#[derive(Clone, Copy, Debug)]
pub struct Clock {
    pub position: f64,
    pub at_ms: f64,
    pub speed: f64,
    pub paused: bool,
}

impl Clock {
    pub fn from_json(v: &Value) -> Option<Clock> {
        Some(Clock {
            position: v["position"].as_f64()?,
            at_ms: v["atMs"].as_f64()?,
            speed: v["speed"].as_f64().unwrap_or(1.),
            paused: v["paused"].as_bool().unwrap_or(false),
        })
    }
}

/// The song position at a tap made at `tap_ms` (Unix ms). `offset_ms` is the user's tap offset in
/// real time, scaled like the song. `None` while paused: a tap on a still song stamps nothing.
pub fn stamp_tap(c: &Clock, tap_ms: f64, offset_ms: f64) -> Option<Ms> {
    if c.paused {
        return None;
    }
    let ms = c.position * 1000. - (c.at_ms - tap_ms) * c.speed + offset_ms * c.speed;
    Some(ms.max(0.).round() as Ms)
}

// --- Taps ---------------------------------------------------------------------------------------

const LAST_WORD_MIN_MS: Ms = 200;
const LAST_WORD_MAX_MS: Ms = 2500;
/// The shortest a word may be dragged or moved to.
pub const MIN_WORD_MS: Ms = 30;

/// One voice's words: the lead's, or the background's when `bg`. A line with one voice is that
/// voice whichever is asked.
pub fn voice_of(words: &[Word], bg: bool) -> Vec<usize> {
    let idx: Vec<usize> = (0..words.len()).filter(|&i| words[i].bg == bg).collect();
    if !idx.is_empty() && idx.len() < words.len() {
        idx
    } else {
        (0..words.len()).collect()
    }
}

/// The words one pass of taps times: one voice, or only its untimed words while the rest of it is
/// timed (words added to a timed line, #966).
pub fn pass_of(words: &[Word], bg: bool) -> Vec<usize> {
    let voice = voice_of(words, bg);
    let open: Vec<usize> = voice.iter().copied().filter(|&i| !words[i].timed()).collect();
    if !open.is_empty() && open.len() < voice.len() {
        open
    } else {
        voice
    }
}

/// The pass ends on the voice's last word, so one more tap after it says where that word ends.
pub fn closes(words: &[Word], pass: &[usize]) -> bool {
    let Some(&last) = pass.last() else { return false };
    voice_of(words, words[last].bg).last() == Some(&last)
}

pub fn two_voices(words: &[Word]) -> bool {
    words.iter().any(|w| w.bg) && words.iter().any(|w| !w.bg)
}

pub fn voice_timed(words: &[Word], bg: bool) -> bool {
    voice_of(words, bg).iter().all(|&i| words[i].timed())
}

/// The voice the taps go to when a line is picked: the lead until timed, then the background.
pub fn start_voice(words: &[Word]) -> bool {
    two_voices(words) && voice_timed(words, false) && !voice_timed(words, true)
}

/// One pass of taps as word timings: tap `k` starts word `pass[k]` and ends the word before it in
/// the pass; a word followed by a timed word ends where that one starts; one more tap after the
/// voice's last word ends it, else it runs to `line_end` within reason. `None` until every word of
/// the pass has its tap, so a pass stopped halfway never replaces what the line had.
pub fn words_from_pass(
    words: &[Word],
    pass: &[usize],
    taps: &[Option<Ms>],
    line_end: Option<Ms>,
) -> Option<Vec<Word>> {
    let n = pass.len();
    if n == 0 {
        return None;
    }
    let mut starts: Vec<Ms> = Vec::with_capacity(n);
    for k in 0..n {
        let t = taps.get(k).copied().flatten()?;
        starts.push(t.max(starts.last().copied().unwrap_or(0)));
    }
    let voice = voice_of(words, words[pass[0]].bg);
    let mut out = words.to_vec();
    for k in 0..n {
        let i = pass[k];
        let at = voice.iter().position(|&v| v == i)?;
        let s = starts[k];
        let end = match voice.get(at + 1) {
            Some(&nx) if k + 1 < n && pass[k + 1] == nx => starts[k + 1],
            Some(&nx) => out[nx].start.unwrap_or(s + LAST_WORD_MIN_MS).max(s + MIN_WORD_MS),
            None => match taps.get(n).copied().flatten() {
                Some(c) => c.max(s),
                None => line_end.unwrap_or(0).max(s + LAST_WORD_MIN_MS).min(s + LAST_WORD_MAX_MS),
            },
        };
        out[i].start = Some(s);
        out[i].end = Some(end);
        // A timed word before it, left out of the pass, ends where it starts.
        if let Some(&p) = at.checked_sub(1).and_then(|a| voice.get(a)) {
            if !pass.contains(&p) {
                if let (Some(ps), Some(pe)) = (out[p].start, out[p].end) {
                    out[p].end = Some(pe.min(s).max(ps + MIN_WORD_MS));
                }
            }
        }
    }
    Some(out)
}

/// The line with new word timings: its start and end follow its words (the earliest start and
/// latest end: background vocals can begin before the lead and run on after it).
pub fn with_words(line: &Line, words: Vec<Word>) -> Line {
    let time = words.iter().filter_map(|w| w.start).min().or(line.time);
    let end = words.iter().filter_map(|w| w.end).max().or(line.end);
    Line { words, time, end, dirty: true, ..line.clone() }
}

/// The line pass: this line starts at `t`.
pub fn set_line_time(line: &Line, t: Ms) -> Line {
    Line { time: Some(t), end: None, dirty: true, ..line.clone() }
}

/// The line pass is owed while a line with words, or a break, has no start.
pub fn needs_line_time(line: &Line) -> bool {
    (!line.words.is_empty() || line.gap) && line.time.is_none()
}

// --- The loop -----------------------------------------------------------------------------------

/// Song ms played before the line starts and after it ends, so a tap is never on the seam.
pub const LEAD_IN_MS: Ms = 1200;
pub const LEAD_OUT_MS: Ms = 600;
const OPEN_LINE_MS: Ms = 5000;
const LONGEST_LINE_MS: Ms = 15000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    pub start: Ms,
    pub end: Ms,
}

/// The line's start: its own, else its earliest word's.
pub fn start_of(line: &Line) -> Option<Ms> {
    line.time.or_else(|| line.words.iter().filter_map(|w| w.start).min())
}

/// The first line after `i` to start later than it.
fn next_start(lines: &[Line], i: usize) -> Option<usize> {
    let start = start_of(&lines[i])?;
    (i + 1..lines.len()).find(|&k| lines[k].time.is_some_and(|t| t > start))
}

/// Another singer has the line after `i`, and may come in before `i` is over.
pub fn answered(lines: &[Line], i: usize) -> bool {
    next_start(lines, i).is_some_and(|j| !lines[j].gap && lines[j].agent != lines[i].agent)
}

/// The line's extent in song ms, `None` before it has a start. `spill` (timing what is often sung
/// over the next line's start) reaches to the end of the next line too.
pub fn line_span(lines: &[Line], i: usize, duration: Ms, spill: bool) -> Option<Range> {
    let line = lines.get(i)?;
    let start = start_of(line)?;
    let mut end =
        line.words.iter().filter_map(|w| w.end).max().unwrap_or(0).max(line.end.unwrap_or(0));
    let j = next_start(lines, i);
    if end <= start {
        end = match j.and_then(|j| lines[j].time) {
            None => start + OPEN_LINE_MS,
            Some(t) => t.min(start + LONGEST_LINE_MS),
        };
    }
    if spill {
        let over = match j {
            Some(j) => line_span(lines, j, 0, false).map_or(start + OPEN_LINE_MS, |r| r.end),
            None => start + OPEN_LINE_MS,
        };
        end = end.max(over.min(start + LONGEST_LINE_MS));
    }
    if duration > 0 {
        end = end.min(duration);
    }
    Some(Range { start, end: end.max(start + 1) })
}

/// What plays, over and over, while a line is tapped.
pub fn loop_range(lines: &[Line], i: usize, duration: Ms, spill: bool) -> Option<Range> {
    let span = line_span(lines, i, duration, spill)?;
    let end = span.end + LEAD_OUT_MS;
    let range = Range {
        start: span.start.saturating_sub(LEAD_IN_MS),
        end: if duration > 0 { end.min(duration) } else { end },
    };
    // Timing past the song's end (pasted or imported) leaves nothing to loop.
    (range.end > range.start).then_some(range)
}

/// How long after a seek the position may still be the old one.
pub const SEEK_SETTLE_MS: f64 = 400.;
const BEFORE_SLACK_MS: f64 = 500.;

/// The loop wraps: the song is past its end, or well before its start.
pub fn loop_wraps(range: Range, pos_ms: f64, since_seek_ms: f64) -> bool {
    since_seek_ms >= SEEK_SETTLE_MS
        && (pos_ms >= range.end as f64 || pos_ms < range.start as f64 - BEFORE_SLACK_MS)
}

/// Song ms at `fraction` (0..1) across `range`, within the song.
pub fn time_at_fraction(range: Range, fraction: f64, duration: Ms) -> Ms {
    let f = fraction.clamp(0., 1.);
    let ms = (range.start as f64 + f * (range.end - range.start) as f64).round().max(0.) as Ms;
    if duration > 0 {
        ms.min(duration)
    } else {
        ms
    }
}

// --- Dragging a word ----------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edge {
    Start,
    End,
}

/// Move one edge of word `k` to `t`. Words keep their order and never overlap within their voice:
/// a start moves between the word before's start and its own end, and the word before ends there
/// if it was touching or would overlap; an end moves between its own start and the next word's
/// start. The last word's end is free up to `max`.
pub fn move_edge(words: &[Word], k: usize, side: Edge, t: f64, max: Ms) -> Vec<Word> {
    let mut out = words.to_vec();
    let Some((s, e)) = words.get(k).and_then(|w| Some((w.start?, w.end?))) else { return out };
    let voice = voice_of(words, words[k].bg);
    let Some(at) = voice.iter().position(|&v| v == k) else { return out };
    let prev = at.checked_sub(1).map(|a| voice[a]);
    let next = voice.get(at + 1).copied();
    match side {
        Edge::Start => {
            let lo = prev.and_then(|p| words[p].start).map_or(0, |ps| ps + MIN_WORD_MS);
            let hi = e.saturating_sub(MIN_WORD_MS);
            if lo > hi {
                return out;
            }
            let v = (t.round().max(0.) as Ms).clamp(lo, hi);
            out[k].start = Some(v);
            if let Some(pe) = prev.and_then(|p| words[p].end) {
                out[prev.unwrap()].end = Some(if pe == s { v } else { pe.min(v) });
            }
        }
        Edge::End => {
            let lo = s + MIN_WORD_MS;
            let hi = next.and_then(|n| words[n].start).unwrap_or(max.max(lo));
            if lo > hi {
                return out;
            }
            out[k].end = Some((t.round().max(0.) as Ms).clamp(lo, hi));
        }
    }
    out
}

/// Move word `k` whole so it starts at `to` (#959), its length kept. It comes away from its
/// neighbours: one it leaves keeps its time, and one it runs into is pushed along ahead of it,
/// its own length kept, and so on down the line, never off the song's ends. Words keep their
/// order in their voice.
pub fn move_word(words: &[Word], k: usize, to: f64, max: Ms) -> Vec<Word> {
    let mut out = words.to_vec();
    let Some((s, e)) = words.get(k).and_then(|w| Some((w.start?, w.end?))) else { return out };
    let len = e - s;
    let voice = voice_of(words, words[k].bg);
    let Some(at) = voice.iter().position(|&v| v == k) else { return out };
    let span = |w: &Word| Some((w.start?, w.end?));
    let before: Vec<usize> = voice[..at].iter().copied().filter(|&p| words[p].timed()).collect();
    let after: Vec<usize> = voice[at + 1..].iter().copied().filter(|&n| words[n].timed()).collect();
    let lens = |ix: &[usize]| ix.iter().filter_map(|&i| span(&words[i])).map(|(a, b)| b - a).sum();
    // As far as the words it pushes leave room for: packed against the song's start or end.
    let lo: Ms = lens(&before);
    let hi = max.max(e).saturating_sub(len + lens(&after)).max(lo);
    let v = (to.round().max(0.) as Ms).clamp(lo, hi);
    out[k].start = Some(v);
    out[k].end = Some(v + len);
    let mut edge = v + len;
    for &n in &after {
        let Some((ns, ne)) = span(&out[n]) else { continue };
        if ns >= edge {
            break;
        }
        out[n].start = Some(edge);
        out[n].end = Some(edge + (ne - ns));
        edge += ne - ns;
    }
    let mut edge = v;
    for &p in before.iter().rev() {
        let Some((ps, pe)) = span(&out[p]) else { continue };
        if pe <= edge {
            break;
        }
        out[p].end = Some(edge);
        out[p].start = Some(edge - (pe - ps));
        edge -= pe - ps;
    }
    out
}

// --- Copying timing -----------------------------------------------------------------------------

/// A run of lines' timing relative to its first line's start (#864, #959): what Copy timing keeps.
#[derive(Clone, Debug, PartialEq)]
pub struct Pattern {
    /// Per line: its start's offset, and each word's start and end offsets.
    pub lines: Vec<(i64, Vec<(i64, i64)>)>,
}

/// The timing of `lines`, every one timed (a break by its start), or `None`.
pub fn pattern(lines: &[Line]) -> Option<Pattern> {
    let base = start_of(lines.first()?)? as i64;
    let lines = lines
        .iter()
        .map(|l| {
            if l.words.is_empty() {
                return Some((l.time? as i64 - base, Vec::new()));
            }
            if !words_timed(l) {
                return None;
            }
            let words = l
                .words
                .iter()
                .map(|w| (w.start.unwrap() as i64 - base, w.end.unwrap() as i64 - base))
                .collect();
            Some((start_of(l)? as i64 - base, words))
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Pattern { lines })
}

/// `words` timed like `src` (offsets) from `at`. As many words take theirs one for one; otherwise
/// the source's rhythm is stretched over the target's words, so the line keeps its length.
fn retime(words: &[Word], src: &[(i64, i64)], at: i64) -> Vec<Word> {
    let place = |ms: i64| Some((at + ms).max(0) as Ms);
    if words.len() == src.len() {
        return words
            .iter()
            .zip(src)
            .map(|(w, &(s, e))| Word { start: place(s), end: place(e.max(s)), ..w.clone() })
            .collect();
    }
    let m = src.len();
    // The source's word boundaries as a curve over 0..=m.
    let curve = |x: f64| -> f64 {
        let j = x.floor() as usize;
        let point = |j: usize| if j < m { src[j].0 as f64 } else { src[m - 1].1 as f64 };
        if j >= m {
            return point(m);
        }
        point(j) + (point(j + 1) - point(j)) * (x - j as f64)
    };
    let n = words.len();
    words
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let a = curve(i as f64 * m as f64 / n as f64).round() as i64;
            let b = curve((i + 1) as f64 * m as f64 / n as f64).round() as i64;
            Word { start: place(a), end: place(b.max(a)), ..w.clone() }
        })
        .collect()
}

/// `pat` laid over `lines` from `at` (the first line's start): each line takes its own line's
/// timing, as many lines as the pattern has. `None` when there are not that many lines.
pub fn paste(lines: &[Line], pat: &Pattern, at: Ms) -> Option<Vec<Line>> {
    if lines.len() < pat.lines.len() || pat.lines.is_empty() {
        return None;
    }
    let at = at as i64;
    let out = lines
        .iter()
        .zip(&pat.lines)
        .map(|(l, (off, src))| {
            if l.words.is_empty() || src.is_empty() {
                return Line { time: Some((at + off).max(0) as Ms), dirty: true, ..l.clone() };
            }
            with_words(l, retime(&l.words, src, at))
        })
        .collect();
    Some(out)
}

// --- Submitting ---------------------------------------------------------------------------------

const MAX_LINES: usize = 1000;
const MAX_LINE_BYTES: usize = 500;
const MAX_WORDS: usize = 100;
const MAX_WORD_BYTES: usize = 100;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Missing {
    /// No line has any text.
    pub empty: bool,
    /// Lines whose words are not all timed, and breaks with no start, by id, in order.
    pub untimed: Vec<u32>,
    /// Lines the service would refuse for their size.
    pub too_long: Vec<u32>,
    pub too_many: bool,
}

impl Missing {
    pub fn ready(&self) -> bool {
        !self.empty && !self.too_many && self.untimed.is_empty() && self.too_long.is_empty()
    }
}

/// What stands between the draft and a submission. Every sung line word-timed.
pub fn missing(lines: &[Line]) -> Missing {
    let sung = || lines.iter().filter(|l| !l.words.is_empty());
    Missing {
        empty: sung().next().is_none(),
        untimed: lines
            .iter()
            .filter(
                |l| if l.words.is_empty() { l.gap && l.time.is_none() } else { !words_timed(l) },
            )
            .map(|l| l.id)
            .collect(),
        too_long: sung()
            .filter(|l| {
                l.words.len() > MAX_WORDS
                    || line_text(l).len() > MAX_LINE_BYTES
                    || l.words.iter().any(|w| w.text.len() > MAX_WORD_BYTES)
            })
            .map(|l| l.id)
            .collect(),
        too_many: lines.len() > MAX_LINES,
    }
}

fn wire(w: &LyricWord) -> LyricWord {
    LyricWord { text: w.text.clone(), start_ms: w.start_ms, end_ms: w.end_ms, bg: w.bg }
}

/// A loaded line as the service stores one: a translation another provider added is not part of it.
fn canon(l: &LyricLine) -> LyricLine {
    LyricLine {
        time_ms: l.time_ms,
        end_time_ms: l.end_time_ms,
        text: l.text.clone(),
        words: Some(l.words.as_deref().unwrap_or(&[]).iter().map(wire).collect()),
        agent: l.agent.clone().filter(|a| valid_agent(a)),
        romanized: l.romanized.clone(),
        romanized_words: l.romanized_words.as_ref().map(|w| w.iter().map(wire).collect()),
        ..Default::default()
    }
}

/// The lines to submit, sorted by start. An untouched line goes out as loaded; an edited one is
/// rebuilt from its words, keeping the source's romanization only while the text is unchanged.
/// A break goes out as a timed line with no text; empty lines are left out.
pub fn build_lines(lines: &[Line]) -> Vec<LyricLine> {
    let mut out: Vec<LyricLine> = Vec::new();
    for l in lines {
        if let Some(orig) = l.orig.as_ref().filter(|_| !l.dirty) {
            let mut c = canon(orig);
            c.time_ms = c.time_ms.or(l.time);
            if c.time_ms.is_some() {
                out.push(c);
            }
            continue;
        }
        if l.words.is_empty() {
            if let Some(t) = l.time.filter(|_| l.gap) {
                out.push(LyricLine {
                    time_ms: Some(t),
                    words: Some(Vec::new()),
                    ..Default::default()
                });
            }
            continue;
        }
        let mut floor = [0, 0];
        let words: Vec<LyricWord> = l
            .words
            .iter()
            .filter_map(|w| {
                let (s, e) = (w.start?, w.end?);
                let v = usize::from(w.bg);
                let start = s.max(floor[v]);
                floor[v] = start;
                Some(LyricWord {
                    text: w.text.clone(),
                    start_ms: start,
                    end_ms: e.max(start),
                    bg: w.bg,
                })
            })
            .collect();
        let first = words.iter().map(|w| w.start_ms).min();
        let time = match (l.time, first) {
            (Some(t), Some(f)) => t.min(f),
            (t, f) => t.or(f).unwrap_or(0),
        };
        let last_end = words.iter().map(|w| w.end_ms).max().unwrap_or(time);
        let text = line_text(l);
        let same_text = l.orig.as_ref().is_some_and(|o| collapse(&o.text) == collapse(&text));
        // A reading's word times follow the words: kept only while those are untouched.
        let same_words =
            same_text && l.orig.as_ref().is_some_and(|o| o.words.as_deref() == Some(&words[..]));
        out.push(LyricLine {
            time_ms: Some(time),
            end_time_ms: Some(l.end.unwrap_or(last_end).max(last_end).max(time)),
            text,
            words: Some(words),
            agent: l.agent.clone().filter(|a| valid_agent(a)),
            romanized: own_reading(l),
            romanized_words: l
                .orig
                .as_ref()
                .filter(|_| same_words)
                .and_then(|o| o.romanized_words.as_ref().map(|w| w.iter().map(wire).collect())),
            ..Default::default()
        });
    }
    // Stable: two lines on one instant keep the order they were written in.
    out.sort_by_key(|l| l.time_ms.unwrap_or(0));
    out
}

// --- Drafts -------------------------------------------------------------------------------------

/// A song's lyric in progress, kept on disk between visits (the web's `Draft`, same JSON).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub video_id: String,
    pub lines: Vec<Line>,
    pub next_id: u32,
    pub base_revision: Option<i64>,
    pub improving: bool,
    /// `None` for a draft from before names: what is sent then leaves the live names alone.
    pub singers: Option<Singers>,
    pub title: String,
    pub artists: String,
    pub thumbnail: Option<String>,
    pub saved_at: i64,
}

fn opt_ms(v: Option<Ms>) -> Value {
    v.map_or(Value::Null, Value::from)
}

pub fn pack(d: &Draft) -> Value {
    let lines: Vec<Value> = d
        .lines
        .iter()
        .map(|l| {
            let words: Vec<Value> = l
                .words
                .iter()
                .map(|w| json!({ "text": w.text, "start": opt_ms(w.start), "end": opt_ms(w.end), "bg": w.bg }))
                .collect();
            json!({
                "id": l.id, "words": words, "time": opt_ms(l.time), "end": opt_ms(l.end),
                "agent": l.agent, "gap": l.gap, "dirty": l.dirty,
                "orig": l.orig.as_deref().and_then(|o| serde_json::to_value(o).ok()),
            })
        })
        .collect();
    json!({
        "v": 1, "videoId": d.video_id, "lines": lines, "nextId": d.next_id,
        "baseRevision": d.base_revision, "improving": d.improving, "singers": d.singers,
        "title": d.title, "artists": d.artists, "thumbnail": d.thumbnail, "savedAt": d.saved_at,
    })
}

fn ms_of(v: &Value) -> Result<Option<Ms>, ()> {
    match v {
        Value::Null => Ok(None),
        v => v
            .as_f64()
            .filter(|x| x.is_finite() && *x >= 0.)
            .map(|x| Some(x.round() as Ms))
            .ok_or(()),
    }
}

/// A stored draft, or `None` for anything that is not one for this song: the file is the user's
/// to edit, and a draft the page cannot draw must not take it down.
pub fn unpack(v: &Value, video_id: &str) -> Option<Draft> {
    if v["v"] != 1 || v["videoId"] != video_id {
        return None;
    }
    let mut ids = Vec::new();
    let lines = v["lines"]
        .as_array()?
        .iter()
        .map(|l| {
            let id = u32::try_from(l["id"].as_u64()?).ok()?;
            if ids.contains(&id) {
                return None;
            }
            ids.push(id);
            let words = l["words"]
                .as_array()?
                .iter()
                .map(|w| {
                    Some(Word {
                        text: w["text"].as_str()?.to_owned(),
                        start: ms_of(&w["start"]).ok()?,
                        end: ms_of(&w["end"]).ok()?,
                        bg: w["bg"].as_bool().unwrap_or(false),
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            Some(Line {
                id,
                words,
                time: ms_of(&l["time"]).ok()?,
                end: ms_of(&l["end"]).ok()?,
                agent: l["agent"].as_str().map(str::to_owned),
                gap: l["gap"].as_bool().unwrap_or(false),
                orig: serde_json::from_value(l["orig"].clone()).ok().map(Arc::new),
                dirty: l["dirty"].as_bool().unwrap_or(false),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    if lines.is_empty() {
        return None;
    }
    let singers = v["singers"].as_object().and_then(|o| {
        o.iter()
            .map(|(a, n)| Some((a.clone(), n.as_str()?.to_owned())))
            .collect::<Option<Singers>>()
    });
    let text = |k: &str| v[k].as_str().unwrap_or("").trim().to_owned();
    Some(Draft {
        video_id: video_id.to_owned(),
        next_id: (v["nextId"].as_u64().unwrap_or(0) as u32)
            .max(ids.iter().max().copied().unwrap_or(0) + 1),
        lines,
        base_revision: v["baseRevision"].as_i64(),
        improving: v["improving"].as_bool().unwrap_or(false),
        singers: singers.filter(|s| s.keys().all(|a| valid_agent(a))),
        title: text("title"),
        artists: text("artists"),
        thumbnail: v["thumbnail"].as_str().filter(|s| !s.is_empty()).map(str::to_owned),
        saved_at: v["savedAt"].as_i64().unwrap_or(0),
    })
}

/// Gives a stored draft its song: the Tauri app's drafts from before it kept one have none. A
/// cover it already has stays, and so does everything else.
pub fn name(v: &mut Value, title: &str, artists: &str, thumbnail: Option<&str>) {
    let Some(o) = v.as_object_mut() else { return };
    o.insert("title".into(), title.into());
    o.insert("artists".into(), artists.into());
    let has_cover = o.get("thumbnail").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
    if let Some(th) = thumbnail.filter(|_| !has_cover) {
        o.insert("thumbnail".into(), th.into());
    }
}

/// How far a draft is: how many sung lines are timed, and how many lines are sung.
pub fn progress(lines: &[Line]) -> (usize, usize) {
    let sung: Vec<&Line> = lines.iter().filter(|l| !l.words.is_empty()).collect();
    (sung.iter().filter(|l| words_timed(l)).count(), sung.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timed(text: &str, s: Ms, e: Ms) -> Word {
        Word { text: text.into(), start: Some(s), end: Some(e), bg: false }
    }

    fn line(words: Vec<Word>) -> Line {
        let mut l = Line { id: 1, words, ..Default::default() };
        l.time = start_of(&l);
        l
    }

    #[test]
    fn a_singer_with_no_line_left_stays_in_the_menu() {
        let sung = |a: &str| Line { agent: Some(a.into()), ..Default::default() };
        let lines = [sung("v4"), sung("v1000")];
        assert_eq!(agents(&lines, &[]), ["v1", "v2", "v4"]);
        let kept = ["v3".to_string(), "v1000".into(), "x".into()];
        assert_eq!(agents(&lines, &kept), ["v1", "v2", "v3", "v4"]);
    }

    #[test]
    fn the_field_and_the_words_go_both_ways() {
        let w = parse_field("danc|ing in  the|dark");
        assert_eq!(w, ["danc", "ing ", "in ", "the", "dark"]);
        let words: Vec<Word> = w.into_iter().map(Word::new).collect();
        assert_eq!(field_text(&words), "danc|ing in the|dark");
    }

    #[test]
    fn a_line_another_singer_answers_can_run_over_theirs() {
        let sung = |a: &str, words: Vec<Word>| Line { agent: Some(a.into()), ..line(words) };
        let open = Line { time: Some(1000), ..sung("v1", vec![Word::new("held ")]) };
        let mut lines = vec![open, sung("v2", vec![timed("over", 3000, 6000)])];
        assert!(answered(&lines, 0));
        assert!(!answered(&lines, 1), "nobody after the last line");
        assert_eq!(loop_range(&lines, 0, 0, false).unwrap().end, 3000 + LEAD_OUT_MS);
        assert_eq!(loop_range(&lines, 0, 0, true).unwrap().end, 6000 + LEAD_OUT_MS);
        // The tap that ends its last word may come after the other singer's start, and it goes out.
        let taps = [Some(1000), Some(4500)];
        lines[0] = with_words(
            &lines[0],
            words_from_pass(&lines[0].words, &[0], &taps, Some(3000)).unwrap(),
        );
        let out = build_lines(&lines);
        assert_eq!((out[0].end_time_ms, out[1].time_ms), (Some(4500), Some(3000)));
        lines[1].agent = Some("v1".into());
        assert!(!answered(&lines, 0), "one singer is never over themself");
        lines[1] = gap_line(2, Some(3000));
        assert!(!answered(&lines, 0), "a break is nobody");
    }

    #[test]
    fn a_dash_on_its_own_is_no_word_to_tap() {
        assert_eq!(auto_split("lamp - boat"), ["lamp - ", "boat"]);
        assert_eq!(
            auto_split("- lamp \u{2014} \u{2013} boat -"),
            ["- lamp \u{2014} \u{2013} ", "boat -"]
        );
        assert_eq!(auto_split("-"), ["-"]);
        assert_eq!(auto_split("la-la re- -do"), ["la-la ", "re- ", "-do"], "one in a word stays");
        // Both ways through the field, and a split word keeps its parts.
        let words: Vec<Word> = parse_field("hel|lo - you").into_iter().map(Word::new).collect();
        assert_eq!(field_text(&words), "hel|lo - you");
        // Timed by someone as a word: it stays until the line is edited or split again, and then its
        // time goes to the word before it.
        let l = line(vec![timed("lamp ", 0, 400), timed("- ", 400, 500), timed("boat", 500, 900)]);
        assert_eq!(set_line_text(&l, "lamp - boat"), None);
        let joined = resplit_line(&l).unwrap();
        assert_eq!(joined.words, [timed("lamp - ", 0, 500), timed("boat", 500, 900)]);
        let fixed = set_line_text(&l, "lamp - boats").unwrap();
        assert_eq!(fixed.words, [timed("lamp - ", 0, 500), timed("boats", 500, 900)]);
        // Under a word still held, sung by the other voice, or first in the line.
        let bg = |w: Word| Word { bg: true, ..w };
        let l = line(vec![
            timed("- ", 0, 90),
            timed("lamp ", 100, 1000),
            bg(timed("- ", 400, 500)),
            bg(timed("boat", 1000, 1400)),
        ]);
        let fixed = set_line_text(&l, "- lamp - boats").unwrap();
        assert_eq!(fixed.words, [timed("- lamp - ", 100, 1000), bg(timed("boats", 1000, 1400))]);
        // A part of a split word is not one.
        let l = line(vec![timed("la", 0, 100), timed("-", 100, 200), timed("la", 200, 300)]);
        assert_eq!(undash(&l.words), l.words);
    }

    #[test]
    fn a_split_word_shares_its_time_by_letters() {
        let l = line(vec![timed("hello ", 1000, 2000), timed("world", 2000, 2400)]);
        let out = set_line_text(&l, "hel|lo world").unwrap();
        assert_eq!(
            out.words,
            [timed("hel", 1000, 1600), timed("lo ", 1600, 2000), timed("world", 2000, 2400)]
        );
        // And joined again, the word spans both.
        let back = set_line_text(&out, "hello world").unwrap();
        assert_eq!(back.words[0], timed("hello ", 1000, 2000));
    }

    #[test]
    fn a_word_added_to_a_timed_line_is_the_only_one_tapped() {
        let l = line(vec![timed("a ", 0, 500), timed("b ", 500, 900), timed("c", 900, 1300)]);
        let out = set_line_text(&l, "a b new c").unwrap();
        assert_eq!(out.words[3], timed("c", 900, 1300));
        assert!(!out.words[2].timed());
        let pass = pass_of(&out.words, false);
        assert_eq!(pass, [2]);
        assert!(!closes(&out.words, &pass), "the next word is timed: no closing tap");
        let words = words_from_pass(&out.words, &pass, &[Some(700)], None).unwrap();
        assert_eq!(words[2], timed("new ", 700, 900));
        assert_eq!(words[1], timed("b ", 500, 700), "the word before gives way");
    }

    #[test]
    fn a_full_pass_and_its_closing_tap() {
        let words: Vec<Word> = ["one ", "two"].map(Word::new).to_vec();
        let pass = pass_of(&words, false);
        assert!(closes(&words, &pass));
        assert_eq!(words_from_pass(&words, &pass, &[Some(100)], None), None);
        let out = words_from_pass(&words, &pass, &[Some(100), Some(400), Some(900)], None).unwrap();
        assert_eq!(out, [timed("one ", 100, 400), timed("two", 400, 900)]);
        let open = words_from_pass(&words, &pass, &[Some(100), Some(400)], None).unwrap();
        assert_eq!(open[1].end, Some(600), "the last word runs its minimum without a closing tap");
    }

    #[test]
    fn splitting_a_line_inside_a_word_keeps_every_time() {
        let l = line(vec![timed("abcd ", 0, 400), timed("ef", 400, 600)]);
        let (a, b) = split_line(&l, "abcd ef", 2, 2).unwrap();
        assert_eq!(a.words, [timed("ab", 0, 200)]);
        assert_eq!(b.words, [timed("cd ", 200, 400), timed("ef", 400, 600)]);
        assert_eq!(b.time, Some(200));
    }

    #[test]
    fn a_word_dropped_and_one_added_keeps_the_times_of_those_that_stayed() {
        let w = vec![timed("one ", 0, 100), timed("two ", 100, 200), timed("three", 200, 300)];
        let t: Vec<String> = ["two ", "three ", "four"].iter().map(|s| s.to_string()).collect();
        let out = reword(&w, &t);
        assert_eq!(out[..2], [timed("two ", 100, 200), timed("three ", 200, 300)]);
        assert!(!out[2].timed());
        // A typo keeps its word's time.
        let t: Vec<String> = ["one ", "tow ", "three"].iter().map(|s| s.to_string()).collect();
        assert_eq!(reword(&w, &t)[1], timed("tow ", 100, 200));
    }

    #[test]
    fn a_moved_word_comes_away_and_pushes_what_it_runs_into() {
        let w = vec![timed("a ", 200, 500), timed("b ", 500, 900), timed("c", 1000, 1300)];
        // Away from the word before: that one keeps its time.
        let out = move_word(&w, 1, 600., 5000);
        assert_eq!(out, [timed("a ", 200, 500), timed("b ", 600, 1000), timed("c", 1000, 1300)]);
        // Into it: it is pushed back, its length kept.
        assert_eq!(
            move_word(&w, 1, 400., 5000)[..2],
            [timed("a ", 100, 400), timed("b ", 400, 800)]
        );
        // Past the next one: that one goes ahead of it.
        assert_eq!(
            move_word(&w, 1, 2000., 5000)[1..],
            [timed("b ", 2000, 2400), timed("c", 2400, 2700)]
        );
        // Never off either end of the song.
        assert_eq!(move_word(&w, 1, 0., 5000)[..2], [timed("a ", 0, 300), timed("b ", 300, 700)]);
        assert_eq!(
            move_word(&w, 1, 9000., 3000)[1..],
            [timed("b ", 2300, 2700), timed("c", 2700, 3000)]
        );
    }

    #[test]
    fn timing_pastes_one_for_one_or_stretched() {
        let src = vec![
            line(vec![timed("x ", 1000, 1200), timed("y", 1300, 1500)]),
            line(vec![timed("z", 2000, 2500)]),
        ];
        let pat = pattern(&src).unwrap();
        let target = vec![
            line(["p ", "q"].map(Word::new).to_vec()),
            line(["r ", "s"].map(Word::new).to_vec()),
        ];
        let out = paste(&target, &pat, 10_000).unwrap();
        assert_eq!(out[0].words, [timed("p ", 10_000, 10_200), timed("q", 10_300, 10_500)]);
        assert_eq!(out[0].time, Some(10_000));
        // One source word over two: the second line's 500 ms shared.
        assert_eq!(out[1].words, [timed("r ", 11_000, 11_250), timed("s", 11_250, 11_500)]);
        assert_eq!(paste(&target[..1], &pat, 0), None, "a pattern of two needs two lines");
    }

    #[test]
    fn lines_go_out_sorted_and_breaks_as_empty_lines() {
        let a = Line {
            id: 1,
            words: vec![timed("late", 5000, 5400)],
            time: Some(5000),
            dirty: true,
            ..Default::default()
        };
        let b = gap_line(2, Some(1000));
        let out = build_lines(&[a, b]);
        assert_eq!(out[0].time_ms, Some(1000));
        assert_eq!(out[0].text, "");
        assert_eq!(out[1].end_time_ms, Some(5400));
    }

    #[test]
    fn a_draft_without_its_song_is_named_and_keeps_the_rest() {
        let mut v = json!({
            "v": 1, "videoId": "abcdefghijk", "nextId": 2, "baseRevision": null, "improving": false,
            "lines": [{ "id": 1, "words": [{ "text": "la", "start": 10, "end": 20 }] }],
        });
        name(&mut v, "Song", "Artist", Some("https://x/a.jpg"));
        let d = unpack(&v, "abcdefghijk").unwrap();
        assert_eq!((d.title.as_str(), d.artists.as_str()), ("Song", "Artist"));
        assert_eq!(d.thumbnail.as_deref(), Some("https://x/a.jpg"));
        assert_eq!((d.lines.len(), d.next_id, d.saved_at), (1, 2, 0));
        name(&mut v, "Song", "Artist", Some("https://x/b.jpg"));
        assert_eq!(v["thumbnail"], "https://x/a.jpg", "a cover it had stays");
        let mut not_a_draft = json!([1]);
        name(&mut not_a_draft, "Song", "Artist", None);
        assert_eq!(not_a_draft, json!([1]));
    }

    #[test]
    fn a_draft_round_trips_and_a_bad_one_is_none() {
        let d = Draft {
            video_id: "dQw4w9WgXcQ".into(),
            lines: vec![line(vec![timed("hi", 1, 2)]), gap_line(2, None)],
            next_id: 3,
            singers: Some(Singers::from([("v1".into(), "Ann".into())])),
            title: "Song".into(),
            ..Default::default()
        };
        let back = unpack(&pack(&d), "dQw4w9WgXcQ").unwrap();
        assert_eq!(back, d);
        assert_eq!(unpack(&pack(&d), "another_id1"), None);
        let mut bad = pack(&d);
        bad["lines"][0]["words"][0]["start"] = json!(-5);
        assert_eq!(unpack(&bad, "dQw4w9WgXcQ"), None);
    }

    #[test]
    fn missing_says_what_stands_in_the_way() {
        let lines = vec![
            line(vec![timed("a", 0, 1)]),
            Line { id: 2, words: vec![Word::new("b")], ..Default::default() },
            gap_line(3, None),
        ];
        let m = missing(&lines);
        assert_eq!(m.untimed, [2, 3], "the line with an untimed word and the break with no start");
        assert!(!m.ready());
    }
}
