//! Lyrics fetching.
//!
//! Every provider sits in one list the user orders and switches off in Settings (`lyrics_providers`,
//! read by `provider_order`). A fresh install asks them in `PROVIDERS` order:
//!
//! 0. **Limusic** (`lyrics.limusic.app`, our own): word-timed lyrics filed by video id. It fills
//!    itself from Unison and LyricsPlus (`send_hint`), so it answers for those songs first.
//! 1. **Unison** (Better Lyrics' crowdsourced database, #342): community syncs, mostly word-timed
//!    TTML, filed by video id, so timed to the exact upload playing.
//! 2. **LyricsPlus** (YouLyPlus' backend): Apple Music lyrics as KPOE JSON, word-timed, with
//!    Apple's own romanization. Checked against our length, since its search strays.
//! 3. **Lrc.Red**: Apple's catalogue keyed by ISRC, word-timed for most popular songs, some of
//!    them by a model rather than by Apple. It took Boidu's place (#814): Boidu only answered from
//!    a cache, and refused 7 of 16 less-known songs, 5 of which Lrc.Red has word-timed.
//! 4. **LRCLIB**: `/api/get` (exact), then `/api/search` (fuzzy, ±5s). Free, no key, best coverage.
//! 5. **YouTube Music**: `next(videoId)` → lyrics browseId → mobile-client browse
//!    (`timedLyricsData`), else the subtitles the video's uploader wrote in the language sung
//!    (`subtitles_get`), else the plain text with YouTube's attribution.
//! 6. **Netease / QQ / Kugou**: synced LRC, plus translations from Netease. Search hits are matched
//!    on length (`best_by_duration`); these catalogues rank remixes next to originals.
//!
//! Synced beats plain: the first synced answer down the list wins, and only when none is synced
//! does the first plain one. Each provider returns its own best (synced if it has it), so the
//! plain pass costs no second request. With `lyrics_prefer_words` on, word-timed beats line-synced
//! the same way, at the cost of waiting on every provider for a song nobody has word-timed.
//!
//! Results are cached in SQLite (`lyrics_cache`): hits forever, "no lyrics" verdicts for 24h.
//! A cached hit is shown as it is and brought up to date behind it (`refresh_stale`): Limusic's
//! own lyric is checked for a newer revision once a day, any other one asks Limusic once a week
//! whether it has the song by now.
//! A run where every provider merely *errored* (offline) caches nothing, so lyrics come back
//! when the network does. A song's source picked by hand in the lyrics footer (`choose_source`),
//! or its timing nudged (`set_offset`), is `pinned` and outlives a change to the order. A pinned
//! Limusic lyric still follows its revisions: picking Limusic picks its lyric, not one version of it
//! (#722).
//! Everything is best-effort: a lyrics failure is never a user error.

pub mod translate;

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::stream::{FuturesOrdered, StreamExt};
use innertube::NextResult;
use serde::{Deserialize, Serialize};

use crate::db::Db;
use crate::state::AppState;

/// How long a cached "no lyrics found" verdict suppresses refetching.
const MISS_TTL_SECS: i64 = 24 * 3600;

/// How old a cached Limusic lyric gets before its revision is looked at again: an edit approved
/// since should reach the people who already have the song.
const RECHECK_LIMUSIC_SECS: i64 = 24 * 3600;

/// How old any other cached lyric gets before Limusic is asked whether it has the song by now.
const RECHECK_OTHER_SECS: i64 = 7 * 24 * 3600;

/// How far apart `fetch` starts the providers. A first answer takes ~0.4-0.7s (timed 2026-10-16),
/// so a hit at the top of the list usually sends one or two requests below it, and a miss
/// everywhere costs about the slowest provider plus 7 × this instead of all of them added up.
const STAGGER: Duration = Duration::from_millis(300);

/// The most one provider may take in `fetch`, all of its requests together. Reading in order means
/// a stalled provider holds back every answer below it; LRCLIB alone could sit for 2 × 15s.
const PROVIDER_BUDGET: Duration = Duration::from_secs(10);

const LRCLIB_ROOT: &str = "https://lrclib.net/api";

/// Every provider, in the order a fresh install asks them. The user's order lives in the
/// `lyrics_providers` setting; this is the default and the list of what exists.
pub const PROVIDERS: [&str; 9] =
    ["limusic", "unison", "lyricsplus", "lrcred", "lrclib", "youtube", "netease", "qq", "kugou"];

/// The attribution a provider's lyrics carry (`Lyrics::source`), also its name in Settings.
pub fn provider_name(id: &str) -> &'static str {
    match id {
        "limusic" => "Limusic",
        // No longer asked, but lyrics Limusic mirrored from it still name it.
        "boidu" => "Boidu",
        "unison" => "Unison",
        "lyricsplus" => "LyricsPlus",
        "lrcred" => "Lrc.Red",
        "lrclib" => "LRCLIB",
        "youtube" => "YouTube Music",
        "netease" => "Netease Cloud Music",
        "qq" => "QQ Music",
        "kugou" => "Kugou",
        _ => "",
    }
}

/// The `lyrics_providers` setting as `(id, on)` in the user's order: ids top to bottom, `-id` for
/// one switched off. Whatever it doesn't name (all of them on a fresh install, or a provider a
/// later release adds) follows in the default order, switched on, unless every source it names is
/// off: someone who wanted no lyrics doesn't get a new provider asked behind their back. Limusic
/// is the exception to "follows": a saved order that doesn't name it gets it first, where it
/// belongs, since it answers for the songs the sources below it would. Named, it stays put.
pub fn provider_order(setting: Option<&str>) -> Vec<(&'static str, bool)> {
    let mut out: Vec<(&'static str, bool)> = Vec::new();
    for tok in setting.unwrap_or_default().split(',').map(str::trim) {
        let (id, on) = tok.strip_prefix('-').map_or((tok, true), |id| (id, false));
        if let Some(&p) = PROVIDERS.iter().find(|p| **p == id) {
            if !out.iter().any(|(q, _)| *q == p) {
                out.push((p, on));
            }
        }
    }
    let all_off = !out.is_empty() && out.iter().all(|(_, on)| !on);
    for p in PROVIDERS {
        if !out.iter().any(|(q, _)| *q == p) {
            let at = if p == "limusic" { 0 } else { out.len() };
            out.insert(at, (p, !all_off));
        }
    }
    out
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub on: bool,
}

/// The provider list for Settings and the source picker, in the user's order.
pub fn providers(state: &AppState) -> Vec<ProviderInfo> {
    provider_order(state.db.get_setting("lyrics_providers").as_deref())
        .into_iter()
        .map(|(id, on)| ProviderInfo { id, name: provider_name(id), on })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LyricWord {
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
    /// Background vocals: Limusic's `bg`, Apple's `x-bg` (TTML) and `isBackground` (KPOE). The
    /// lyrics view draws them smaller, under the lead.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bg: bool,
}

/// One display line. `time_ms` present ⇔ the line is synced (a plain-lyrics response has none).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LyricLine {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_time_ms: Option<u64>,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub words: Option<Vec<LyricWord>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translation: Option<String>,
    /// Latin-script reading of `text` (#202). Apple's arrives with the lyrics and is cached with
    /// them; the local engine's is filled on every answer by `romanize::fill`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub romanized: Option<String>,
    /// The reading, word-timed like the line so it can sweep with it: Apple's arrives timed,
    /// `romanize::fill` times any other on a word-synced line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub romanized_words: Option<Vec<LyricWord>>,
    /// Which singer the line belongs to: `v1`, `v2`, ... and `v1000` for everyone together. The
    /// lyrics view puts a second singer on the opposite side and everyone in the middle, and names
    /// them from `Lyrics::singers`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

impl LyricLine {
    pub fn simple(time_ms: Option<u64>, text: String) -> Self {
        Self { time_ms, text, ..Default::default() }
    }
}

/// What the UI gets (and what `lyrics_cache` stores as JSON).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Lyrics {
    /// Attribution shown in the panel footer ("LRCLIB", "Source: Musixmatch", …).
    pub source: String,
    /// The `PROVIDERS` id that answered, so the source picker can tick it.
    #[serde(default)]
    pub provider: String,
    pub synced: bool,
    #[serde(default)]
    pub instrumental: bool,
    pub lines: Vec<LyricLine>,
    /// Picked by hand, or its timing nudged: kept when the provider order changes.
    #[serde(default)]
    pub pinned: bool,
    /// Timing nudge for this song in ms, positive = lyrics later.
    #[serde(default)]
    pub offset_ms: i64,
    /// Limusic's revision of the lyric, which is what `refresh_stale` asks about. `None` from any
    /// other source, and in a row cached before it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<i64>,
    /// Who synced a community lyric on Limusic, oldest first, for the footer's credit. Empty for
    /// everything else, an anonymous contributor's lyric included.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub authors: Vec<String>,
    /// The provider Limusic mirrored the lyric from ("Boidu"), named in the source picker while
    /// the footer says Limusic alone. `None` from every other source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// The video id Limusic files this lyric under: the song's own, or another upload of the same
    /// song (YouTube Music has one per album, single, compilation). Votes, reports and edits go
    /// there (`filed_id`). `None` from every other source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limusic_id: Option<String>,
    /// Singers' names by the `agent` their lines carry (`{"v1": "Lady Gaga"}`), from Limusic only
    /// (#768). The lyrics view puts a name above the first line of each of that singer's turns.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub singers: BTreeMap<String, String>,
}

pub struct LyricsRequest {
    pub video_id: String,
    pub title: String,
    pub artists: String,
    pub album: Option<String>,
    /// Track length in seconds (mpv's), tightens LRCLIB matching. `None`/0 when unknown yet.
    pub duration: Option<f64>,
    /// Title and artist typed in the source picker: the video id no longer says what to look up.
    pub searched: bool,
}

/// Entry point for the `get_lyrics` command, romanized. `source: None` is the song's lyrics (cached,
/// or down the provider list). `Some(id)` asks that one provider alone and caches nothing: the
/// source picker's preview, which also works for a provider switched off in Settings.
pub async fn get_lyrics(
    state: &AppState,
    req: LyricsRequest,
    source: Option<String>,
) -> Result<Option<Lyrics>, String> {
    let own = source.is_none();
    let lyrics = match source {
        Some(id) => preview(state, req, &id).await?,
        None => cached_or_fetched(state, req).await,
    };
    // The song's own lyrics are the ones on screen: a community lyric's author learns it was seen.
    if let Some(l) = lyrics.as_ref().filter(|_| own) {
        crate::limusic::viewed(l);
    }
    Ok(lyrics.map(|mut l| {
        crate::romanize::fill(&mut l);
        // Not on a preview: the source picker says which sources bring a translation themselves.
        if own {
            translate::fill(&state.db, &mut l);
        }
        l
    }))
}

/// The source picker's choice for one song. `Some(id)`: that provider's lyrics, kept for the song
/// (a miss leaves what was there). `None`: forget the choice and let the list decide again.
pub async fn choose_source(
    state: &AppState,
    req: LyricsRequest,
    source: Option<String>,
) -> Option<Lyrics> {
    let video_id = req.video_id.clone();
    let mut lyrics = match source {
        Some(id) => {
            let mut l = preview(state, req, &id).await.ok().flatten()?;
            l.pinned = true;
            if let Ok(json) = serde_json::to_string(&l) {
                state.db.put_lyrics(&video_id, Some(&json), now_secs());
            }
            l
        }
        None => {
            state.db.delete_lyrics(&video_id);
            cached_or_fetched(state, req).await?
        }
    };
    crate::romanize::fill(&mut lyrics);
    translate::fill(&state.db, &mut lyrics);
    Some(lyrics)
}

/// What the lyric editor opens with.
#[derive(Debug, Default, Serialize)]
pub struct EditorStart {
    /// The song's lyrics as their provider sent them, or `None` when nothing has any.
    pub lyrics: Option<Lyrics>,
    /// The revision the service has live for the song, which a submission must name as its base.
    /// `None` when it has none, or couldn't be asked.
    pub base_revision: Option<i64>,
}

/// The song's lyrics for the lyric editor, without `romanize::fill`: a reading this app worked
/// out is not the source's, and the editor's lines are what get submitted. When the service has a
/// live lyric for the song, those are its own lines (a cached copy from before singers and
/// background vocals were kept lacks them) and its revision; otherwise the same lyrics the panel
/// shows (cached, or down the provider list).
pub async fn editor_start(state: &AppState, req: LyricsRequest) -> EditorStart {
    let id = req.video_id.clone();
    let mut live = crate::limusic::live(&filed_id(state, &id)).await;
    let mut lyrics = live.as_mut().and_then(|l| l.lyrics.take());
    if lyrics.is_none() {
        lyrics = cached_or_fetched(state, req).await;
        // That walk can find the lyric on another upload of the song: an edit is to that one.
        if live.is_none() && filed_id(state, &id) != id {
            live = crate::limusic::live(&filed_id(state, &id)).await;
            lyrics = live.as_mut().and_then(|l| l.lyrics.take()).or(lyrics);
        }
    }
    EditorStart {
        lyrics: lyrics.filter(|l| !l.instrumental),
        base_revision: live.map(|l| l.revision),
    }
}

/// One provider's lyrics for the lyric editor's source chooser: the source picker's preview minus
/// `romanize::fill`, for the reason `editor_start` gives. An instrumental answer is no lyrics here.
pub async fn editor_source(
    state: &AppState,
    req: LyricsRequest,
    id: &str,
) -> Result<Option<Lyrics>, String> {
    Ok(preview(state, req, id).await?.filter(|l| !l.instrumental))
}

/// The most text `parse_file` reads. A long song word by word as TTML is about 100 KB.
const FILE_MAX_BYTES: usize = 1024 * 1024;

fn lrc_time(ms: u64) -> String {
    let cs = ms / 10 + u64::from(ms % 10 >= 5);
    format!("{:02}:{:02}.{:02}", cs / 6000, cs / 100 % 60, cs % 100)
}

/// The words' text with the spaces put back where the line's own text has them between a word and
/// the next one found in it. Some sources send bare words ("Hello", "world"), and a lyric improved
/// from one keeps them in the lines nobody touched, which would read as one run-together word.
/// Text the words don't have (a comma) has no timing and stays out, as in the editor's `wordsOf`.
fn spaced_words(line: &LyricLine, words: &[LyricWord]) -> Vec<String> {
    let collapse = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let joined: String = words.iter().map(|w| w.text.as_str()).collect();
    if collapse(&joined) == collapse(&line.text) {
        return words.iter().map(|w| w.text.clone()).collect();
    }
    // Where each word is in the line, in order: a start and an end, `None` when it isn't there.
    let mut at = 0;
    let found: Vec<Option<(usize, usize)>> = words
        .iter()
        .map(|w| {
            let bare = w.text.trim();
            let start = at + line.text[at..].find(bare).filter(|_| !bare.is_empty())?;
            at = start + bare.len();
            Some((start, at))
        })
        .collect();
    words
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let Some((_, end)) = found[i] else { return w.text.clone() };
            let next = found[i + 1..].iter().flatten().next().map_or(line.text.len(), |f| f.0);
            let bare = w.text.trim();
            if i + 1 < words.len() && line.text[end..next].contains(char::is_whitespace) {
                format!("{bare} ")
            } else {
                bare.to_owned()
            }
        })
        .collect()
}

/// Word-synced lines as Enhanced LRC: a `[mm:ss.cc]` row per line and a `<mm:ss.cc>` tag at each
/// word, with a closing tag where a pause follows. Untimed lines are left out.
pub fn to_elrc(lines: &[LyricLine]) -> String {
    let mut rows = Vec::new();
    for line in lines {
        let Some(start) = line.time_ms else { continue };
        let words = line.words.as_deref().unwrap_or_default();
        if words.is_empty() {
            rows.push((start, line.text.replace(['\r', '\n'], " ")));
            continue;
        }
        let texts = spaced_words(line, words);
        // LRC has one timing stream per row. Put overlapping backing vocals on their own row.
        for bg in [false, true] {
            let mut voice = words.iter().zip(&texts).filter(|(w, _)| w.bg == bg).peekable();
            let Some((first, _)) = voice.peek() else { continue };
            let cue = if bg { first.start_ms } else { start };
            let mut body = String::new();
            while let Some((word, text)) = voice.next() {
                body.push_str(&format!("<{}>", lrc_time(word.start_ms)));
                body.push_str(&text.replace(['\r', '\n'], " "));
                // Without a closing tag a reader holds the word until the next word starts.
                if voice.peek().map(|(w, _)| w.start_ms) != Some(word.end_ms) {
                    body.push_str(&format!("<{}>", lrc_time(word.end_ms)));
                }
            }
            rows.push((cue, body));
        }
    }
    rows.sort_by_key(|(cue, _)| *cue);
    rows.into_iter().map(|(cue, text)| format!("[{}]{}\n", lrc_time(cue), text)).collect()
}

/// "Artist - Title.lrc", the name players look for beside the audio file. Only what a file name
/// can't hold is taken out (`<>:"/\|?*` and control characters), and it stays well under the 255
/// bytes Linux allows, cut at a whole character.
pub fn lrc_file_name(title: &str, artists: &str) -> String {
    let clean = |s: &str| {
        let s: String = s
            .chars()
            .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { ' ' } else { c })
            .collect();
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let name =
        [clean(artists), clean(title)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>();
    let mut out = String::new();
    for c in name.join(" - ").chars() {
        if out.len() + c.len_utf8() > 200 {
            break;
        }
        out.push(c);
    }
    // A leading dot hides the file on Linux and macOS.
    let out = out.trim_start_matches(['.', ' ']).trim_end();
    match out {
        "" => "lyrics.lrc".into(),
        _ if windows_device(out) => format!("_{out}.lrc"),
        _ => format!("{out}.lrc"),
    }
}

/// Windows keeps device names for itself, whatever follows the first dot.
pub fn windows_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
}

/// `Lyrics::provider` of the listener's own file. Not one of `PROVIDERS`: nothing asks for it.
pub const FILE: &str = "file";
/// Past what any song has. The lyrics view lays out every line, so a file of a hundred thousand
/// short ones would hang it.
const FILE_MAX_LINES: usize = 2000;
const FILE_MAX_LINE_BYTES: usize = 2000;
const FILE_MAX_LINE_WORDS: usize = 500;
const DAY_MS: u64 = 24 * 3600 * 1000;

/// A lyric file as the lyrics of a song, named after the file. `Err` is a code: `too_large`,
/// `untimed` (nothing in it to follow the song by) or `unreadable`.
fn from_file(name: &str, text: &str) -> Result<Lyrics, &'static str> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text); // or `[offset:]` on row one is missed
    let mut lines = parse_file(text).map_err(|_| "too_large")?;
    let long = |l: &LyricLine| {
        l.text.len() > FILE_MAX_LINE_BYTES
            || l.words.as_ref().is_some_and(|w| w.len() > FILE_MAX_LINE_WORDS)
    };
    if lines.len() > FILE_MAX_LINES || lines.iter().any(long) {
        return Err("too_large");
    }
    for l in &mut lines {
        for w in l.words.iter_mut().flatten() {
            w.end_ms = w.end_ms.max(w.start_ms);
            if w.end_ms > DAY_MS {
                return Err("unreadable");
            }
        }
        if l.time_ms.max(l.end_time_ms).is_some_and(|t| t > DAY_MS) {
            return Err("unreadable");
        }
    }
    let l = unsync_flat(from_parsed(name, lines).ok_or("untimed")?);
    if !l.synced {
        return Err("untimed");
    }
    // `[offset:+250]`, the head's nudge: positive shows the lyrics sooner, the reverse of ours.
    let offset = text.lines().find_map(|l| {
        l.trim().strip_prefix("[offset:")?.strip_suffix(']')?.trim().parse::<i64>().ok()
    });
    let offset_ms = -offset.unwrap_or(0).clamp(-15_000, 15_000);
    Ok(Lyrics { provider: FILE.into(), pinned: true, offset_ms, ..l })
}

fn read_file(path: &Path) -> Result<Lyrics, &'static str> {
    // Never a pipe or a device, which may not end.
    if !std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
        return Err("unreadable");
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(FILE_MAX_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|_| "unreadable")?;
    if bytes.len() > FILE_MAX_BYTES {
        return Err("too_large");
    }
    let text = String::from_utf8(bytes).map_err(|_| "not_utf8")?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    from_file(&name, &text)
}

/// The listener's own lyric file (LRC, enhanced LRC, TTML) as a song's lyrics, kept like a source
/// picked by hand until another is chosen. A file that can't be used changes nothing, and `Err` is
/// its code: `too_large`, `not_utf8`, `untimed` or `unreadable`.
pub async fn load_file(state: &AppState, video_id: &str, path: PathBuf) -> Result<Lyrics, String> {
    let mut l =
        crate::rt::spawn_blocking(move || read_file(&path)).await.map_err(|_| "unreadable")??;
    let json = serde_json::to_string(&l).map_err(|e| e.to_string())?;
    state.db.put_lyrics(video_id, Some(&json), now_secs());
    crate::romanize::fill(&mut l);
    Ok(l)
}

/// Write synced lyrics as an LRC file, timed as they show: a nudge is in the times, since most
/// players skip the `[offset:]` tag.
pub fn save_file(lyrics: &Lyrics, path: &Path) -> std::io::Result<()> {
    let at = |ms: u64| ms.saturating_add_signed(lyrics.offset_ms);
    let mut lines = lyrics.lines.clone();
    for l in &mut lines {
        l.time_ms = l.time_ms.map(at);
        for w in l.words.iter_mut().flatten() {
            (w.start_ms, w.end_ms) = (at(w.start_ms), at(w.end_ms));
        }
    }
    std::fs::write(path, to_elrc(&lines))
}

/// A lyric file's lines for the editor, by the same parsers the providers go through. Empty for
/// plain text, which has nothing to parse: the editor takes it line by line as it is.
pub fn parse_file(text: &str) -> Result<Vec<LyricLine>, String> {
    if text.len() > FILE_MAX_BYTES {
        return Err("too_large".into());
    }
    // Windows editors put a mark ahead of UTF-8, which would hide the first line's cue.
    Ok(parse_lrc_or_ttml(text.strip_prefix('\u{feff}').unwrap_or(text)))
}

/// Nudge a song's timing. Pins what it applies to, so the nudge isn't lost to a reorder that would
/// fetch lyrics timed differently. Only a cached song can keep one; the view still applies it. The
/// song's lyrics on its music video (`on_video`) are nudged where they are cached, the song's row.
pub async fn set_offset(state: &AppState, video_id: &str, offset_ms: i64) {
    let row = |id: &str| {
        let json = state.db.get_lyrics(id, now_secs(), MISS_TTL_SECS).flatten()?;
        serde_json::from_str::<Lyrics>(&json).ok()
    };
    let (mut id, mut lyrics) = (video_id.to_owned(), row(video_id));
    if !lyrics.as_ref().is_some_and(kept_on_video) {
        // Without a segment map the video is on its own timing, and so is its nudge.
        let twin = state.video_twin(video_id).await.filter(|(_, segments)| !segments.is_empty());
        if let Some((song, _)) = twin {
            lyrics = row(&song);
            id = song;
        }
    }
    let Some(mut l) = lyrics else { return };
    l.offset_ms = offset_ms;
    l.pinned = true;
    if let Ok(json) = serde_json::to_string(&l) {
        state.db.put_lyrics(&id, Some(&json), now_secs());
    }
}

async fn cached_or_fetched(state: &AppState, req: LyricsRequest) -> Option<Lyrics> {
    let now = now_secs();
    let video_id = req.video_id.clone();
    let twin = song_of_video(state, &req).await;
    if let Some((cached, at)) = state.db.get_lyrics_row(&video_id, now, MISS_TTL_SECS) {
        let cached = cached.and_then(|json| serde_json::from_str::<Lyrics>(&json).ok());
        let kept = twin.is_none() || cached.as_ref().is_some_and(kept_on_video);
        // Cached before `ask` caught one-cue lyrics (#539): ask the chain again, unless the
        // source was picked by hand, which stays and reads as plain.
        if kept && !cached.as_ref().is_some_and(|l| is_flat(l) && !l.pinned) {
            if let Some(l) = &cached {
                refresh_stale(state, &req, l, now - at);
            }
            return cached.map(decode_cached).map(unsync_flat);
        }
    }
    let (mut lyrics, mut cacheable) = match twin {
        Some((song, segments)) => on_video(state, &req, song, &segments).await,
        None => fetch(state, req).await,
    };
    // The video's own subtitles when its song has none, or it was resolved after YouTube's turn.
    if lyrics.is_none() && source_on(state, "youtube") {
        if let Some(l) = subtitles_get(state, &video_id).await {
            (lyrics, cacheable) = (Some(Lyrics { provider: "youtube".into(), ..l }), true);
        }
    }
    // Picked by hand or loaded from a file while the sources were asked: that stands.
    let picked = state.db.get_lyrics(&video_id, now, MISS_TTL_SECS).flatten();
    let picked = picked.and_then(|json| serde_json::from_str::<Lyrics>(&json).ok());
    if let Some(l) = picked.filter(|l| l.pinned) {
        return Some(l);
    }
    if cacheable {
        let json = lyrics.as_ref().and_then(|l| serde_json::to_string(l).ok());
        state.db.put_lyrics(&video_id, json.as_deref(), now);
    }
    lyrics
}

/// What a cached lyric is due.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Recheck {
    /// Limusic's own lyric: has its revision moved?
    Revision,
    /// Another source's lyric: does Limusic have the song by now?
    Ask,
}

/// Whether a cached lyric of this age is due a look at Limusic. Never with the Limusic source
/// switched off, and never a pinned one from another source (picked by hand or nudged: the user's,
/// not a cache). Limusic's own is rechecked pinned or not, since an edit is the same lyric, fixed.
/// Another source's lyric asks only where a fresh walk down the list would pick Limusic's
/// word-timed answer over it: Limusic sits above that source, or the lyric is one `fetch` would
/// not have stopped at.
fn recheck_due(
    l: &Lyrics,
    age_secs: i64,
    order: &[(&'static str, bool)],
    prefer_words: bool,
) -> Option<Recheck> {
    let at = |id: &str| order.iter().position(|(p, on)| *p == id && *on);
    let limusic = at("limusic")?;
    if l.provider == "limusic" {
        return (age_secs > RECHECK_LIMUSIC_SECS).then_some(Recheck::Revision);
    }
    if l.pinned {
        return None;
    }
    let wins = !settles(l, prefer_words) || at(&l.provider).map_or(true, |p| limusic < p);
    (wins && age_secs > RECHECK_OTHER_SECS).then_some(Recheck::Ask)
}

/// Bring a cached lyric up to date behind the answer that just went to the screen: one request
/// to Limusic, in the background, and `lyrics-updated` when what it holds differs.
fn refresh_stale(state: &AppState, req: &LyricsRequest, cached: &Lyrics, age_secs: i64) {
    if req.searched || !limusic_has_ids_like(&req.video_id) {
        return;
    }
    let order = provider_order(state.db.get_setting("lyrics_providers").as_deref());
    let prefer_words = state.db.get_setting("lyrics_prefer_words").as_deref() == Some("true");
    let Some(kind) = recheck_due(cached, age_secs, &order, prefer_words) else { return };
    // Stamped before the request leaves, not when it answers: every lyrics view asks for the song
    // on its own, and the second one must find nothing due. It also makes this one request per
    // song per day at most, whatever the answer.
    state.db.touch_lyrics(&req.video_id, now_secs());
    // Limusic's own lyric is asked about where it is filed, which needs no name; anything else
    // asks whether Limusic has the song now, under this id or another upload of it.
    let (ask_id, name) = match (kind, &cached.limusic_id) {
        (Recheck::Revision, Some(filed)) => (filed.clone(), Vec::new()),
        _ => (req.video_id.clone(), limusic_name(req)),
    };
    let (app, id, old) = (state.app.clone(), req.video_id.clone(), cached.clone());
    crate::rt::spawn(async move {
        let known = old.revision.filter(|_| kind == Recheck::Revision);
        let answer = limusic_fetch(&ask_id, &name, known).await.map_err(|e| e.to_string());
        if let Err(e) = &answer {
            tracing::debug!(error = %e, "lyrics: Limusic recheck failed");
        }
        let Some(state) = app.try_state() else { return };
        if apply_recheck(&state.db, &id, kind, &old, answer, now_secs()) {
            tracing::debug!(video_id = %id, "lyrics: cached lyric replaced");
            let _ = app.emit("lyrics-updated", &id);
        }
    });
}

/// What `refresh_stale`'s request means for the cache. True when the lyrics on screen are no
/// longer what the cache holds, so the views should ask again.
fn apply_recheck(
    db: &Db,
    video_id: &str,
    kind: Recheck,
    old: &Lyrics,
    answer: Result<Fresh, String>,
    now: i64,
) -> bool {
    // Pinned, nudged, replaced or cleared while the request was away: not the row that was due.
    let row = db
        .get_lyrics(video_id, now, MISS_TTL_SECS)
        .flatten()
        .and_then(|json| serde_json::from_str::<Lyrics>(&json).ok());
    if !row.is_some_and(|r| {
        (r.pinned, r.offset_ms, &r.provider, r.revision)
            == (old.pinned, old.offset_ms, &old.provider, old.revision)
    }) {
        return false;
    }
    match answer {
        Err(_) => {
            // Offline is not "Limusic doesn't have it": a week is too long to wait on that.
            if kind == Recheck::Ask {
                db.touch_lyrics(video_id, now - RECHECK_OTHER_SECS + RECHECK_LIMUSIC_SECS);
            }
            false
        }
        Ok(Fresh::Same) => false,
        // A reviewer took Limusic's lyric down: the next look walks the list again.
        Ok(Fresh::Gone) if kind == Recheck::Revision => {
            db.delete_lyrics(video_id);
            true
        }
        Ok(Fresh::Gone) => false,
        Ok(Fresh::New(new)) => {
            let mut new =
                Lyrics { provider: "limusic".into(), pinned: old.pinned, ..unsync_flat(new) };
            // A nudge was against the old timing: re-timed lines drop it.
            if new.lines == old.lines {
                new.offset_ms = old.offset_ms;
            }
            // A rename shows too: the credit is read when the service answers.
            let changed =
                new.lines != old.lines || new.source != old.source || new.authors != old.authors;
            if let Ok(json) = serde_json::to_string(&new) {
                db.put_lyrics(video_id, Some(&json), now);
            }
            changed
        }
    }
}

/// One provider on its own, uncached. `next()` only when that provider needs it (YouTube's browseId)
/// or the length is unknown: the picker previews every provider at once, and they'd all ask.
async fn preview(state: &AppState, req: LyricsRequest, id: &str) -> Result<Option<Lyrics>, String> {
    let Some((song, segments)) = song_of_video(state, &req).await else {
        return preview_as(state, req, id).await;
    };
    // What `on_video` shows from this source, or the video's own when the song has none.
    if id == "limusic" {
        if let Some(own) = video_own(&req).await {
            return Ok(Some(own));
        }
    }
    match preview_as(state, song, id).await? {
        Some(l) => Ok(Some(onto_video(l, &segments))),
        None => preview_as(state, req, id).await,
    }
}

async fn preview_as(
    state: &AppState,
    mut req: LyricsRequest,
    id: &str,
) -> Result<Option<Lyrics>, String> {
    let next = if id == "youtube" || req.duration.is_none() {
        resolve(state, &mut req).await
    } else {
        Ok(None)
    };
    ask(id, state, &req, &next).await
}

/// `next()` for the track, filling in what the request lacks. It carries the lyrics browseId AND,
/// via its seed item, the exact length of the cut this videoId plays. The queue item often has no
/// duration (card plays; stream-cache replays skip /player entirely), and duration is what keeps
/// the fuzzy providers from matching a differently-timed cut, so resolve it here where it's always
/// available. Same for the album: a play from search has none, and LRCLIB's exact match keys on it.
///
/// `Ok(None)` for a local file: its duration came off the file itself, and YouTube has nothing for
/// it. `Err` when `next()` failed, which is not the same as YouTube having no lyrics.
async fn resolve(state: &AppState, req: &mut LyricsRequest) -> Result<Option<NextResult>, String> {
    if crate::local::is_local_song(&req.video_id) {
        return Ok(None);
    }
    let client = state.clients.get(innertube::METADATA_CLIENT).ok_or("no metadata client")?;
    let next = state.it.next(client, Some(&req.video_id), None).await.map_err(|e| e.to_string())?;
    let seed = next.items.iter().find(|i| i.video_id == req.video_id);
    if req.duration.is_none() {
        req.duration = seed.and_then(|i| duration_str_secs(i.duration.as_deref()?));
    }
    if req.album.is_none() {
        req.album = seed.and_then(|i| i.album.clone());
    }
    Ok(Some(next))
}

/// Ask one provider. Its lyrics come back tagged with its id. `Err` is transport trouble (or an
/// answer we couldn't read), never "no lyrics", so it can't cache a miss.
async fn ask(
    id: &str,
    state: &AppState,
    req: &LyricsRequest,
    next: &Result<Option<NextResult>, String>,
) -> Result<Option<Lyrics>, String> {
    let e = |e: reqwest::Error| e.to_string();
    let hit = match id {
        "limusic" => limusic_get(req).await.map_err(e),
        "unison" => unison_get(req).await.map_err(e),
        "lyricsplus" => lyricsplus_get(req).await.map_err(e),
        "lrcred" => lrcred_get(req).await.map_err(e),
        "lrclib" => lrclib(req).await.map_err(e),
        "youtube" => match youtube_get(state, next).await {
            Ok(Some(l)) if l.synced && !is_flat(&l) => Ok(Some(l)),
            other => match subtitles_get(state, &req.video_id).await {
                Some(l) => Ok(Some(l)),
                None => other,
            },
        },
        "netease" => netease_get(req).await.map_err(e),
        "qq" => qqmusic_get(req).await.map_err(e),
        "kugou" => kugou_get(req).await.map_err(e),
        _ => Ok(None),
    }?;
    Ok(hit.map(|l| Lyrics { provider: id.to_owned(), ..unsync_flat(l) }))
}

/// Synced lyrics whose lines all share one cue: plain text dressed as synced (#539). LyricsPlus
/// sends some of Apple's untimed lyrics with every line at 0, and any LRC can stamp each line
/// `[00:00.00]`. Shown as synced the panel never scrolls and the last line stays lit, and `fetch`
/// stops at the first synced answer, so a provider with real timings below it is never asked.
/// Word starts count as cues, so a single word-timed line keeps its sweep.
fn is_flat(l: &Lyrics) -> bool {
    let mut cues = l
        .lines
        .iter()
        .flat_map(|l| l.time_ms.into_iter().chain(l.words.iter().flatten().map(|w| w.start_ms)));
    let first = cues.next();
    l.synced && cues.all(|c| Some(c) == first)
}

/// Flat lyrics as plain. Applied in `ask`, where every provider's answer passes: LRCLIB and
/// YouTube declare `synced` themselves rather than going through `from_parsed`.
/// Lyrics cached before TTML entities were decoded (#695) keep `&apos;` forever otherwise.
fn decode_cached(mut l: Lyrics) -> Lyrics {
    let fix = |t: &mut String| {
        if t.contains('&') {
            *t = decode_xml_entities(t);
        }
    };
    for line in &mut l.lines {
        fix(&mut line.text);
        line.romanized.as_mut().map(fix);
        for w in line.words.iter_mut().chain(line.romanized_words.iter_mut()).flatten() {
            fix(&mut w.text);
        }
    }
    l
}

fn unsync_flat(mut l: Lyrics) -> Lyrics {
    if is_flat(&l) {
        l.synced = false;
        for line in &mut l.lines {
            line.time_ms = None;
            line.end_time_ms = None;
            line.words = None;
            line.romanized_words = None;
        }
    }
    l
}

/// A music video paired with a song (#767): a Limusic lyric synced on the video itself, else the
/// song's lyrics moved onto the video's timing. Limusic can't match the two by name, their lengths
/// differ, and any other source's lines are the song's, early by the video's intro. Only the
/// video's own lyric is kept under it: the song's is moved again every time, so it follows the
/// song's cache, its daily check, picks and nudges.
async fn on_video(
    state: &AppState,
    req: &LyricsRequest,
    song: LyricsRequest,
    segments: &[innertube::Segment],
) -> (Option<Lyrics>, bool) {
    if limusic_on(state) {
        if let Some(own) = video_own(req).await {
            return (Some(own), true);
        }
    }
    let song = Box::pin(cached_or_fetched(state, song)).await;
    // Without a segment map (YouTube pairs some only on the album page) the copy keeps the song's
    // timing. It is cached under the video so a nudge there has a row of its own (`set_offset`).
    let cache = song.is_some() && segments.is_empty();
    (song.map(|l| onto_video(l, segments)), cache)
}

/// A Limusic lyric synced on this video itself, asked for by id alone: by name the service could
/// answer with the song, which is timed to the song.
async fn video_own(req: &LyricsRequest) -> Option<Lyrics> {
    match limusic_fetch(&req.video_id, &[], None).await {
        Ok(Fresh::New(l)) => Some(Lyrics { provider: "limusic".into(), ..unsync_flat(l) }),
        _ => None,
    }
}

/// What a music video's cache row may hold and still be shown: its own Limusic lyric, its own
/// subtitles, or a source picked or nudged for it. Anything else was found for the video alone,
/// before its song was known.
fn kept_on_video(l: &Lyrics) -> bool {
    l.pinned || l.limusic_id.is_some() || l.source == SUBTITLED
}

/// The song a queued music video is the other version of, asked for by the video's name with its
/// own length left to `resolve`, and the segments onto the video's timing. `None` for anything else.
async fn song_of_video(
    state: &AppState,
    req: &LyricsRequest,
) -> Option<(LyricsRequest, Vec<innertube::Segment>)> {
    if req.searched {
        return None;
    }
    let (video_id, segments) = state.video_twin(&req.video_id).await?;
    let song = LyricsRequest {
        video_id,
        title: req.title.clone(),
        artists: req.artists.clone(),
        album: req.album.clone(),
        duration: None,
        searched: false,
    };
    Some((song, segments))
}

/// The song's lyrics on its music video: every time moved through YouTube's segment map, the one
/// the Song/Video switch lands by. No longer the service's lyric as filed, so votes, reports and
/// edits on the video are the video's own (`filed_id`).
fn onto_video(mut l: Lyrics, segments: &[innertube::Segment]) -> Lyrics {
    let at = |ms: u64| {
        (crate::state::twin_position(ms as f64 / 1000.0, segments) * 1000.0).round() as u64
    };
    for line in &mut l.lines {
        line.time_ms = line.time_ms.map(at);
        line.end_time_ms = line.end_time_ms.map(at);
        for w in line.words.iter_mut().chain(line.romanized_words.iter_mut()).flatten() {
            (w.start_ms, w.end_ms) = (at(w.start_ms), at(w.end_ms));
        }
    }
    Lyrics { limusic_id: None, revision: None, ..l }
}

/// Down the user's list. Second value: cache the outcome. A hit only when the track's length was
/// known (the fuzzy providers land on wrong *cuts* without it, lyrics seconds off the audio) or the
/// provider matched the video itself; a miss only when some provider answered rather than merely
/// erroring (offline must not poison the cache with a 24h "no lyrics").
async fn fetch(state: &AppState, mut req: LyricsRequest) -> (Option<Lyrics>, bool) {
    let next = resolve(state, &mut req).await;
    if let Err(e) = &next {
        tracing::debug!(error = %e, "lyrics: next() failed");
    }
    let (req, next) = (&req, &next);
    let cacheable =
        |id: &str| req.duration.is_some() || matches!(id, "youtube" | "unison" | "limusic");
    let prefer_words = state.db.get_setting("lyrics_prefer_words").as_deref() == Some("true");

    // Provider i starts at i × STAGGER instead of after provider i-1 answers (#482): a song with no
    // synced lyrics anywhere used to wait on every provider in turn, ~10s. Answers are still read
    // in the user's order, and dropping `answers` on a hit cancels whatever is in flight or unsent.
    let started = std::time::Instant::now();
    let mut answers: FuturesOrdered<_> =
        start_slots(provider_order(state.db.get_setting("lyrics_providers").as_deref()))
            .into_iter()
            .map(|(id, slot)| async move {
                tokio::time::sleep(STAGGER * slot).await;
                let answer = tokio::time::timeout(PROVIDER_BUDGET, ask(id, state, req, next))
                    .await
                    .unwrap_or_else(|_| Err("timed out".into()));
                (id, answer)
            })
            .collect();

    let mut definitive = false;
    // Line-synced, held while a source further down may have it word by word.
    let mut lines: Option<Lyrics> = None;
    let mut plain: Option<Lyrics> = None;
    while let Some((id, answer)) = answers.next().await {
        tracing::debug!(
            provider = id,
            ms = started.elapsed().as_millis() as u64,
            "lyrics: answered"
        );
        match answer {
            Ok(Some(l)) if settles(&l, prefer_words) => {
                send_hint(state, req, &l);
                return (Some(l), cacheable(id));
            }
            Ok(Some(l)) if l.synced => {
                definitive = true;
                lines = lines.or(Some(l));
            }
            Ok(hit) => {
                definitive = true;
                plain = plain.or(hit);
            }
            Err(e) => tracing::debug!(provider = id, error = %e, "lyrics: provider failed"),
        }
    }
    match lines.or(plain) {
        Some(l) => {
            send_hint(state, req, &l);
            let cache = cacheable(&l.provider);
            (Some(l), cache)
        }
        None => (None, definitive),
    }
}

/// The switched-on providers with the `STAGGER` slot each starts in. Limusic takes none: the source
/// after it starts alongside it, or every song Limusic doesn't hold yet would reach the others
/// 300 ms later than it did before Limusic was first in the list.
fn start_slots(order: Vec<(&'static str, bool)>) -> Vec<(&'static str, u32)> {
    let mut slot = 0;
    order
        .into_iter()
        .filter(|(_, on)| *on)
        .map(|(id, _)| {
            let at = slot;
            if id != "limusic" {
                slot += 1;
            }
            (id, at)
        })
        .collect()
}

/// An answer `fetch` stops at: nothing a source further down could beat. Synced beats plain, and with
/// `prefer_words` word-timed (the UI's `lyricsKind` "words") beats line-synced too.
fn settles(l: &Lyrics, prefer_words: bool) -> bool {
    l.instrumental || (l.synced && (word_timed(l) || !prefer_words))
}

fn word_timed(l: &Lyrics) -> bool {
    l.lines.iter().any(|l| l.words.as_ref().is_some_and(|w| !w.is_empty()))
}

/// YouTube Music's own lyrics: the timed ones its mobile app shows, else the plain text under
/// YouTube's attribution ("Source: Musixmatch"). Region-licensed, so often absent.
async fn youtube_get(
    state: &AppState,
    next: &Result<Option<NextResult>, String>,
) -> Result<Option<Lyrics>, String> {
    // A next() answer with no lyrics tab IS "YouTube has no lyrics".
    let bid = match next {
        Ok(n) => n.as_ref().and_then(|n| n.lyrics_browse_id.clone()),
        Err(e) => return Err(e.clone()),
    };
    let Some(bid) = bid else { return Ok(None) };
    if let Some(client) = state.clients.get(innertube::LYRICS_TIMED_CLIENT) {
        match state.it.lyrics_timed(client, &bid).await {
            Ok(lines) if !lines.is_empty() => {
                return Ok(Some(Lyrics {
                    source: "YouTube Music".into(),
                    synced: true,
                    lines: lines
                        .into_iter()
                        .map(|l| LyricLine::simple(Some(l.time_ms), l.text))
                        .collect(),
                    ..Default::default()
                }));
            }
            Ok(_) => {}
            Err(e) => tracing::debug!(error = %e, "lyrics: timed browse failed"),
        }
    }
    let client = state.clients.get(innertube::METADATA_CLIENT).ok_or("no metadata client")?;
    let plain = state.it.lyrics_plain(client, &bid).await.map_err(|e| e.to_string())?;
    Ok(plain.and_then(|p| {
        let source = p.footer.unwrap_or_else(|| "YouTube Music".into());
        plain_from_text(Some(&p.text), &source)
    }))
}

/// The attribution of lyrics that are a video's subtitles.
const SUBTITLED: &str = "YouTube";

/// The words of a video as its uploader subtitled them, timed to it. Only in the language sung, by
/// what YouTube's speech recognition heard: any other track is a translation, and without it
/// nothing says which is which.
async fn subtitles_get(state: &AppState, video_id: &str) -> Option<Lyrics> {
    let get = async {
        let subs = state.subtitles(video_id).await?;
        let track = subs.track(subs.sung.as_deref()?)?;
        let client = state.clients.get(innertube::METADATA_CLIENT)?;
        match state.it.subtitle_cues(client, &track.url).await {
            Ok(cues) => subtitle_lyrics(cues),
            Err(e) => {
                tracing::debug!(video_id, error = %e, "lyrics: no subtitles");
                None
            }
        }
    };
    // Well inside `PROVIDER_BUDGET`: YouTube's plain lyrics are in hand, and must not be lost to it.
    tokio::time::timeout(Duration::from_secs(4), get).await.ok().flatten()
}

/// `None` for the handful that is a greeting or the credits, and for the hundreds of a talk.
fn subtitle_lyrics(cues: Vec<innertube::Cue>) -> Option<Lyrics> {
    let lines = cues.into_iter().map(|c| LyricLine::simple(Some(c.start_ms), c.rows.join(" ")));
    let lines: Vec<LyricLine> = lines.collect();
    if !(8..=400).contains(&lines.len()) {
        return None;
    }
    from_parsed(SUBTITLED, lines)
}

// --- LRCLIB (https://lrclib.net/docs) -------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrclibTrack {
    #[serde(default)]
    instrumental: bool,
    #[serde(default)]
    plain_lyrics: Option<String>,
    #[serde(default)]
    synced_lyrics: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
}

impl LrclibTrack {
    fn has_synced(&self) -> bool {
        self.synced_lyrics.as_deref().is_some_and(|s| !s.trim().is_empty())
    }
}

/// LRCLIB asks integrations to identify themselves via User-Agent.
pub(crate) const LRCLIB_UA: &str =
    concat!("Limusic v", env!("CARGO_PKG_VERSION"), " (https://github.com/SimoHypers/limusic)");

/// A GET to LRCLIB, carrying the two things this API wants from us: who we are, and a bound on how
/// long we will wait. Both used to be baked into a client of our own.
fn get(url: String) -> reqwest::RequestBuilder {
    crate::http::client().get(url).header("User-Agent", LRCLIB_UA).timeout(Duration::from_secs(15))
}

/// LRCLIB as one provider: the exact match, then the fuzzy search for synced lyrics, then whichever
/// plain text either found. Transport trouble only when both requests failed.
async fn lrclib(req: &LyricsRequest) -> Result<Option<Lyrics>, reqwest::Error> {
    let exact = lrclib_get(req).await;
    if let Ok(Some(l)) = exact.as_ref().map(|t| t.as_ref().and_then(lrclib_to_lyrics)) {
        if l.synced || l.instrumental {
            return Ok(Some(l));
        }
    }
    let searched = lrclib_search(req).await;
    if let Ok(Some(l)) = searched.as_ref().map(|t| t.as_ref().and_then(lrclib_to_lyrics)) {
        if l.synced {
            return Ok(Some(l));
        }
    }
    let plain = |r: &Result<Option<LrclibTrack>, reqwest::Error>| match r {
        Ok(Some(t)) => lrclib_to_lyrics(t),
        _ => None,
    };
    match (exact, searched) {
        (Err(e), Err(_)) => Err(e),
        (exact, searched) => Ok(plain(&exact).or_else(|| plain(&searched))),
    }
}

/// `/api/get`: exact signature match. `Ok(None)` = definitive "not in LRCLIB" (404);
/// `Err` = transport trouble (don't cache a negative off it).
async fn lrclib_get(req: &LyricsRequest) -> Result<Option<LrclibTrack>, reqwest::Error> {
    let mut q: Vec<(&str, String)> =
        vec![("track_name", req.title.clone()), ("artist_name", req.artists.clone())];
    if let Some(album) = &req.album {
        q.push(("album_name", album.clone()));
    }
    if let Some(d) = req.duration.filter(|d| *d > 0.0) {
        q.push(("duration", format!("{}", d.round() as i64)));
    }
    let resp = get(format!("{LRCLIB_ROOT}/get")).query(&q).send().await?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    Ok(Some(resp.error_for_status()?.json().await?))
}

/// `/api/search`: fuzzy fallback. The title and artist fields first, then free text when those find
/// nothing synced (#329): the tidied title with the artist, then without. Free text wants every
/// word to match, so one stray word sinks it, and YouTube supplies plenty. A lyric video arrives as
/// "Bad Apple／ Lizz Robinett (English Cover) | Lyrics/Lyric Video [English]" with the uploading
/// channel ("Lyrics Radio") as the artist; only the bare "Bad Apple／ Lizz Robinett" finds it. An
/// artist in native script (容祖兒) also misses the synced copies filed under the romanized name.
/// Free text only with a known length: it is the looser match, and the ±5s window is what keeps it
/// on the right song.
async fn lrclib_search(req: &LyricsRequest) -> Result<Option<LrclibTrack>, reqwest::Error> {
    let fields = [("track_name", req.title.as_str()), ("artist_name", req.artists.as_str())];
    let mut hit = lrclib_search_by(req, &fields).await?;
    let title = search_title(&req.title);
    if hit.as_ref().is_some_and(LrclibTrack::has_synced)
        || req.duration.is_none_or(|d| d <= 0.0)
        || title.is_empty()
    {
        return Ok(hit);
    }
    for q in [format!("{title} {}", req.artists), title] {
        match lrclib_search_by(req, &[("q", q.as_str())]).await {
            Ok(Some(t)) if t.has_synced() => return Ok(Some(t)),
            Ok(free) => hit = hit.or(free),
            Err(_) => {}
        }
    }
    Ok(hit)
}

/// A YouTube title without what no lyrics catalogue files a song under: everything after a `|`
/// and every bracketed aside, "(Official Video)", "[English]", "【MV】" alike.
fn search_title(title: &str) -> String {
    let title = title.split('|').next().unwrap_or_default();
    let mut depth = 0u32;
    let mut out = String::new();
    for c in title.chars() {
        match c {
            '(' | '[' | '【' | '（' => depth += 1,
            ')' | ']' | '】' | '）' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One `/api/search` call. Prefers a synced candidate whose duration is within ±5s of ours (when
/// known); returns the best or `Ok(None)`.
async fn lrclib_search_by(
    req: &LyricsRequest,
    q: &[(&str, &str)],
) -> Result<Option<LrclibTrack>, reqwest::Error> {
    let list: Vec<LrclibTrack> = get(format!("{LRCLIB_ROOT}/search"))
        .query(q)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let ours = req.duration.filter(|d| *d > 0.0);
    // Distance from our track's length; unknown-length candidates rank last but aren't excluded.
    let dist = |t: &LrclibTrack| match (ours, t.duration) {
        (Some(a), Some(b)) => (a - b).abs(),
        _ => f64::INFINITY,
    };
    let close = |t: &LrclibTrack| ours.is_none() || dist(t) <= 5.0;
    // Prefer the synced candidate whose duration is CLOSEST to ours — LRCLIB carries multiple
    // cuts of popular tracks, and a 4s-different cut plays lyrics 4s off the audio.
    let mut best_synced: Option<(f64, LrclibTrack)> = None;
    let mut best_plain: Option<LrclibTrack> = None;
    for t in list {
        if !close(&t) {
            continue;
        }
        if t.has_synced() {
            let d = dist(&t);
            if best_synced.as_ref().is_none_or(|(bd, _)| d < *bd) {
                best_synced = Some((d, t));
            }
        } else if best_plain.is_none() {
            best_plain = Some(t);
        }
    }
    Ok(best_synced.map(|(_, t)| t).or(best_plain))
}

/// Best `Lyrics` an LRCLIB track yields: instrumental > synced > plain > nothing.
fn lrclib_to_lyrics(t: &LrclibTrack) -> Option<Lyrics> {
    if t.instrumental {
        return Some(Lyrics { source: "LRCLIB".into(), instrumental: true, ..Default::default() });
    }
    if let Some(lrc) = t.synced_lyrics.as_deref().filter(|s| !s.trim().is_empty()) {
        let lines = parse_lrc(lrc);
        if !lines.is_empty() {
            // One cue reads as plain here already, so `lrclib` goes on to the search.
            return Some(unsync_flat(Lyrics {
                source: "LRCLIB".into(),
                synced: true,
                lines,
                ..Default::default()
            }));
        }
    }
    plain_from_text(t.plain_lyrics.as_deref(), "LRCLIB")
}

/// Lrc.Red, keyed by ISRC: `/search.json` matches on names and carries every hit's length, then
/// `/s/<isrc>.lrc` is the lyric itself, word-timed with `<mm:ss.cc>` tags where its timing is word
/// by word, one cue per line where it is not. A track it holds no lyric for 404s that file.
///
/// Its 30M tracks are filed by release, so the closest length is what tells the cut apart, and a
/// YouTube upload's title carries words of its own ("... | Lyrics/Lyric Video"): when the first
/// query lands nothing of our length, the cleaned title is asked again on its own.
const LRCRED_ROOT: &str = "https://lrc.red";

/// Lrc.Red's terms want a User-Agent naming the app with a link and a contact email, and a link
/// back wherever its lyrics show (the source picker's row).
const LRCRED_UA: &str = concat!(
    "Limusic v",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/SimoHypers/limusic; contact@limusic.app)"
);

fn lrcred(url: String) -> reqwest::RequestBuilder {
    crate::http::client().get(url).header("User-Agent", LRCRED_UA)
}

#[derive(Deserialize)]
struct LrcRedHit {
    isrc: String,
    /// Track length in seconds.
    #[serde(default)]
    duration: Option<f64>,
}

async fn lrcred_get(req: &LyricsRequest) -> Result<Option<Lyrics>, reqwest::Error> {
    let mut hits = lrcred_search(&format!("{} {}", req.title, req.artists)).await?;
    let mut hit = best_by_duration(req.duration, &hits, |h| h.duration).map(|h| h.isrc.clone());
    // Only with a known length: the title alone finds other artists' songs, and the ±5s window is
    // what keeps it on ours (`lrclib_search` holds back for the same reason).
    if hit.is_none() && req.duration.is_some_and(|d| d > 0.0) {
        let title = search_title(&req.title);
        if !title.is_empty() && title != req.title {
            hits = lrcred_search(&title).await?;
            hit = best_by_duration(req.duration, &hits, |h| h.duration).map(|h| h.isrc.clone());
        }
    }
    let Some(isrc) = hit else {
        return Ok(None);
    };

    let resp = lrcred(format!("{LRCRED_ROOT}/s/{isrc}.lrc"))
        .timeout(Duration::from_secs(8))
        .send()
        .await?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let lrc = resp.error_for_status()?.text().await?;
    Ok(from_parsed("Lrc.Red", parse_lrc_or_ttml(&lrc)))
}

/// The catalogue's name search: an empty list for a query it knows nothing about.
async fn lrcred_search(q: &str) -> Result<Vec<LrcRedHit>, reqwest::Error> {
    let answer =
        get_json(lrcred(format!("{LRCRED_ROOT}/search.json?q={}", urlencoding::encode(q)))).await?;
    Ok(answer.get("hits").and_then(|h| serde_json::from_value(h.clone()).ok()).unwrap_or_default())
}

/// Plain text → un-timed lines (blank lines kept as stanza breaks).
fn plain_from_text(text: Option<&str>, source: &str) -> Option<Lyrics> {
    let text = text?.trim();
    if text.is_empty() {
        return None;
    }
    Some(Lyrics {
        source: source.to_owned(),
        lines: text.lines().map(|l| LyricLine::simple(None, l.trim_end().to_owned())).collect(),
        ..Default::default()
    })
}

/// A provider's parsed lines as a result, or `None` when there was nothing to show.
///
/// `synced` is derived from the lines rather than asserted by the caller. TTML without `begin`
/// attributes, and JSON items carrying text but no time, both parse to real lines with no cue.
/// Declaring those synced puts the UI in its synced view, where no line ever highlights (none has
/// a cue to pass) and clicking one to seek does nothing: lyrics that look broken, rather than
/// lyrics that read as plain text.
fn from_parsed(source: &str, lines: Vec<LyricLine>) -> Option<Lyrics> {
    if lines.is_empty() {
        return None;
    }
    Some(Lyrics {
        source: source.to_owned(),
        // Any cue at all: an LRC with untimed credit or stanza lines is still a synced lyric.
        synced: lines.iter().any(|l| l.time_ms.is_some()),
        lines,
        ..Default::default()
    })
}

// --- LRC parsing ----------------------------------------------------------------------------

/// Parse LRC text (`[mm:ss.xx] line`) into sorted lines. Handles multiple timestamps per line
/// (`[t1][t2]text` — the line repeats at both cues) and skips metadata tags (`[ar:…]`).
/// Timestamped empty lines are kept: they're instrumental gaps the UI can show as such.
fn parse_lrc(lrc: &str) -> Vec<LyricLine> {
    let mut out = Vec::new();
    for raw in lrc.lines() {
        let mut rest = raw.trim();
        let mut times = Vec::new();
        // No chorus comes back a hundred times: a row of cues longer than that is a broken file,
        // and each cue is a copy of the line.
        while let Some(after) = rest.strip_prefix('[').filter(|_| times.len() < 100) {
            let Some(end) = after.find(']') else { break };
            match parse_lrc_time(&after[..end]) {
                Some(ms) => {
                    times.push(ms);
                    rest = after[end + 1..].trim_start();
                }
                // Not a timestamp: a metadata tag ([ar:…] — no times yet, line skipped) or
                // bracketed lyric text ("[Chorus]" — keep it as the line's text).
                None => break,
            }
        }
        for &ms in &times {
            out.push(LyricLine::simple(Some(ms), rest.to_owned()));
        }
    }
    out.sort_by_key(|l| l.time_ms);
    out
}

/// `mm:ss`, `mm:ss.xx`, or `mm:ss.xxx` → milliseconds.
fn parse_lrc_time(tag: &str) -> Option<u64> {
    let (m, rest) = tag.split_once(':')?;
    let m: u64 = m.trim().parse().ok()?;
    let (s, frac) = match rest.split_once('.') {
        Some((s, f)) => (s, Some(f)),
        None => (rest, None),
    };
    let s: u64 = s.trim().parse().ok()?;
    let ms = match frac {
        Some(f) => {
            let digits: String = f.chars().filter(char::is_ascii_digit).take(3).collect();
            let val: u64 = digits.parse().ok()?;
            match digits.len() {
                1 => val * 100,
                2 => val * 10,
                _ => val,
            }
        }
        None => 0,
    };
    // Past a day it is no cue, and a longer number would overflow the sum.
    (m <= 24 * 60 && s <= 24 * 3600).then(|| (m * 60 + s) * 1000 + ms)
}

/// `"3:21"` / `"1:02:03"` → seconds.
fn duration_str_secs(s: &str) -> Option<f64> {
    let mut total: u64 = 0;
    for part in s.split(':') {
        total = total * 60 + part.trim().parse::<u64>().ok()?;
    }
    (total > 0).then_some(total as f64)
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// --- Other providers ------------------------------------------------------------------------

/// A provider's JSON answer, bounded at 8s. Transport trouble and an unreadable body are both
/// `Err`: neither is the provider saying it has no lyrics.
async fn get_json(rb: reqwest::RequestBuilder) -> Result<serde_json::Value, reqwest::Error> {
    rb.timeout(Duration::from_secs(8)).send().await?.error_for_status()?.json().await
}

/// Limusic Lyrics (`lyrics.limusic.app`): our own word-timed lyrics, filed by video id. `origin`
/// says where a lyric came from; the ones mirrored from another provider keep its name in `via`,
/// shown in the source picker, since Unison's licence (ODbL) asks for attribution. Its lines carry
/// the singer (`agent`) and background vocals (`bg`), which the lyrics view draws (`lyricvoices.ts`).
const LIMUSIC_URL: &str = "https://lyrics.limusic.app";

/// Answers are read in the user's order, so while Limusic is first a stalled request holds back
/// lyrics another source already has. A hit or a miss comes off Cloudflare's edge in well under a
/// second; past this the walk moves on, which costs nothing but this one answer.
const LIMUSIC_TIMEOUT: Duration = Duration::from_secs(2);

/// `LIMUSIC_LYRICS_URL` points a dev build at a local or staging server.
pub(crate) fn limusic_root() -> String {
    std::env::var("LIMUSIC_LYRICS_URL").unwrap_or_else(|_| LIMUSIC_URL.into())
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct LimusicAnswer {
    /// Kept a string: a value a newer server adds must not fail the parse.
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub revision: Option<i64>,
    /// Handles, for `origin: "community"` only.
    #[serde(default)]
    pub authors: Vec<String>,
    pub lines: Vec<LyricLine>,
    /// The id the lyric is filed under, which is another upload's when the song's own had none.
    #[serde(default)]
    pub video_id: String,
    /// Absent from a lyric that names no singer, and from a server from before names.
    #[serde(default)]
    pub singers: BTreeMap<String, String>,
    /// A contributor marked the song as having no lyrics; `lines` is empty then.
    #[serde(default)]
    pub instrumental: bool,
}

/// What Limusic says about a song.
#[derive(Debug)]
enum Fresh {
    /// Still the revision that was named (a 304).
    Same,
    /// No lyric for the song.
    Gone,
    New(Lyrics),
}

/// A song the server can know: not a local file, and an id that can go into the path as it is.
fn limusic_has_ids_like(id: &str) -> bool {
    !id.is_empty()
        && id.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
        && !crate::local::is_local_song(id)
}

/// The song's name, which lets Limusic answer with another upload's lyric when this id has none:
/// title, artist and length, or nothing while the length is unknown (it could be any version).
/// The length is whole seconds, so every listener's request is the same edge-cached URL.
fn limusic_name(req: &LyricsRequest) -> Vec<(&'static str, String)> {
    match req.duration.filter(|d| d.is_finite() && *d > 0.0) {
        Some(d) => vec![
            ("title", req.title.trim().to_owned()),
            ("artist", req.artists.trim().to_owned()),
            ("duration", d.round().to_string()),
        ],
        None => Vec::new(),
    }
}

/// The id Limusic files the song's lyric under (`Lyrics::limusic_id`), from the cached lyric, or the
/// song's own. What votes, reports and the editor send, so they reach the lyric on screen.
pub fn filed_id(state: &AppState, video_id: &str) -> String {
    state
        .db
        .get_lyrics(video_id, now_secs(), MISS_TTL_SECS)
        .flatten()
        .and_then(|json| serde_json::from_str::<Lyrics>(&json).ok())
        .and_then(|l| l.limusic_id)
        .unwrap_or_else(|| video_id.to_owned())
}

/// By video id, falling back to the song's name: a typed search or a local file has neither that
/// the server knows.
async fn limusic_get(req: &LyricsRequest) -> Result<Option<Lyrics>, reqwest::Error> {
    if req.searched || !limusic_has_ids_like(&req.video_id) {
        return Ok(None);
    }
    Ok(match limusic_fetch(&req.video_id, &limusic_name(req), None).await? {
        Fresh::New(l) => Some(l),
        Fresh::Same | Fresh::Gone => None,
    })
}

/// The song's lyric, or with `known` (the revision the cache holds) only whether it moved: the
/// revision is the answer's ETag, so an unchanged lyric costs a 304 off Cloudflare's edge.
async fn limusic_fetch(
    id: &str,
    name: &[(&str, String)],
    known: Option<i64>,
) -> Result<Fresh, reqwest::Error> {
    let mut rb = crate::http::client()
        .get(format!("{}/v1/lyrics/{id}", limusic_root().trim_end_matches('/')))
        .query(name)
        .header("User-Agent", LRCLIB_UA)
        .timeout(LIMUSIC_TIMEOUT);
    if let Some(revision) = known {
        rb = rb.header("If-None-Match", format!("\"{revision}\""));
    }
    let resp = rb.send().await?;
    match resp.status() {
        reqwest::StatusCode::NOT_FOUND => Ok(Fresh::Gone),
        reqwest::StatusCode::NOT_MODIFIED => Ok(Fresh::Same),
        _ => {
            let mut answer: LimusicAnswer = resp.error_for_status()?.json().await?;
            // A server from before the fallback doesn't name it: then it is the id asked.
            let filed = match std::mem::take(&mut answer.video_id) {
                v if v.is_empty() => id.to_owned(),
                v => v,
            };
            let lyrics = limusic_to_lyrics(answer).map(|l| Lyrics { limusic_id: Some(filed), ..l });
            Ok(lyrics.map_or(Fresh::Gone, Fresh::New))
        }
    }
}

pub(crate) fn limusic_to_lyrics(a: LimusicAnswer) -> Option<Lyrics> {
    let via = matches!(a.origin.as_str(), "unison" | "boidu" | "lyricsplus")
        .then(|| provider_name(&a.origin).to_string());
    // The service sends five at most; no more than that is ever kept or shown.
    let authors = a.authors.into_iter().filter(|h| !h.trim().is_empty()).take(5).collect();
    let singers = a.singers;
    // Instrumental settles the walk, so the providers below never put another song's words on it.
    let parsed = match a.instrumental {
        true => Lyrics { source: "Limusic".into(), instrumental: true, ..Default::default() },
        false => from_parsed("Limusic", a.lines)?,
    };
    Some(Lyrics { revision: a.revision, authors, via, singers, ..parsed })
}

/// The Limusic source is switched on in Settings.
fn limusic_on(state: &AppState) -> bool {
    source_on(state, "limusic")
}

fn source_on(state: &AppState, id: &str) -> bool {
    let order = provider_order(state.db.get_setting("lyrics_providers").as_deref());
    order.iter().any(|(p, on)| *p == id && *on)
}

/// Whether to tell Limusic about lyrics we just got from a provider it mirrors. Word-timed only,
/// which is all it stores; never for a search (not the video's own lyrics) or a local file; and
/// not when the user has switched the Limusic source off, which is the off switch.
fn hint_due(l: &Lyrics, limusic_on: bool, req: &LyricsRequest) -> bool {
    matches!(l.provider.as_str(), "unison" | "lyricsplus")
        && word_timed(l)
        && limusic_on
        && !req.searched
        && !crate::local::is_local_song(&req.video_id)
}

/// Fire and forget: one small POST per song per install (the hit is cached after), the answer is
/// ignored and a failure is only logged. It never holds up the lyrics.
fn send_hint(state: &AppState, req: &LyricsRequest, l: &Lyrics) {
    if !hint_due(l, limusic_on(state), req) {
        return;
    }
    let mut body = serde_json::json!({
        "video_id": req.video_id,
        "provider": l.provider,
        "title": req.title,
        "artist": req.artists,
    });
    if let Some(album) = req.album.as_deref().filter(|a| !a.is_empty()) {
        body["album"] = album.into();
    }
    if let Some(d) = req.duration.filter(|d| *d > 0.0) {
        body["duration"] = d.into();
    }
    let url = format!("{}/v1/hints", limusic_root().trim_end_matches('/'));
    crate::rt::spawn(async move {
        let sent = crate::http::client()
            .post(url)
            .header("User-Agent", LRCLIB_UA)
            .timeout(Duration::from_secs(8))
            .json(&body)
            .send()
            .await;
        if let Err(e) = sent {
            tracing::debug!(error = %e, "lyrics: Limusic hint failed");
        }
    });
}

/// Unison, Better Lyrics' crowdsourced lyrics (#342). Read-only: a vote is a request signed with a
/// per-user key, so the source picker links the song's page on their site instead.
const UNISON_URL: &str = "https://unison.betterlyrics.org/lyrics";

#[derive(Debug, Deserialize)]
struct UnisonAnswer {
    data: UnisonLyrics,
}

#[derive(Debug, Deserialize)]
struct UnisonLyrics {
    #[serde(default)]
    lyrics: String,
    /// "ttml" (Better Lyrics' composer, Apple's dialect), "lrc" or "plain".
    #[serde(default)]
    format: String,
}

/// By video id, like the extension, and by title for a search typed in the source picker or a local
/// file (no video id). A `v` miss is a 404 without trying song + artist (`routes/lyrics.ts`, despite
/// its README), so asking both ways would cost a second request on every miss.
async fn unison_get(req: &LyricsRequest) -> Result<Option<Lyrics>, reqwest::Error> {
    let q: Vec<(&str, String)> = if req.searched || crate::local::is_local_song(&req.video_id) {
        let mut q = vec![("song", req.title.clone()), ("artist", req.artists.clone())];
        if let Some(d) = req.duration.filter(|d| *d > 0.0) {
            q.push(("duration", format!("{}", d.round() as i64)));
        }
        q
    } else {
        vec![("v", req.video_id.clone())]
    };
    let resp = crate::http::client()
        .get(UNISON_URL)
        .query(&q)
        .header("User-Agent", LRCLIB_UA)
        .timeout(Duration::from_secs(8))
        .send()
        .await?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let answer: UnisonAnswer = resp.error_for_status()?.json().await?;
    Ok(unison_to_lyrics(answer.data))
}

fn unison_to_lyrics(u: UnisonLyrics) -> Option<Lyrics> {
    match u.format.as_str() {
        "plain" => plain_from_text(Some(&u.lyrics), "Unison"),
        _ => from_parsed("Unison", parse_lrc_or_ttml(&u.lyrics)),
    }
}

/// LyricsPlus, the backend of YouLyPlus (#46): Apple Music's word-timed lyrics as KPOE JSON, for
/// far more songs than Boidu's cache holds.
// ponytail: one mirror. Of the six listed in #46 only this one answered on 2026-09-27 (the rest
// were dead, disabled or rate-limited); when it goes, point this at the next live one.
const LYRICSPLUS_URL: &str = "https://lyricsplus.binimum.org/v2/lyrics/get";

#[derive(Debug, Deserialize)]
struct Kpoe {
    /// "Word" when the syllables carry their own timings, "Line" when only the lines do.
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    metadata: KpoeMeta,
    #[serde(default)]
    lyrics: Vec<KpoeLine>,
}

#[derive(Debug, Default, Deserialize)]
struct KpoeMeta {
    /// The song's singers by id: `{"v3": {"type": "group", ...}}`. Read loosely, as `element` is:
    /// a lyric is worth more than who sings it.
    #[serde(default)]
    agents: serde_json::Value,
    /// "3:53.713": the length of the song it matched.
    #[serde(rename = "totalDuration")]
    total_duration: Option<String>,
}

#[derive(Debug, Deserialize)]
struct KpoeLine {
    time: f64,
    duration: f64,
    #[serde(default)]
    text: String,
    #[serde(default)]
    syllabus: Vec<KpoeSyllable>,
    /// Apple's reading, timed like the line (`{"lang": "ko-Latn", "text", "syllabus"}`).
    transliteration: Option<KpoeReading>,
    /// `{"key": "L1", "singer": "v1"}`.
    #[serde(default)]
    element: serde_json::Value,
}

#[derive(Debug, Deserialize)]
struct KpoeReading {
    #[serde(default)]
    text: String,
    #[serde(default)]
    syllabus: Vec<KpoeSyllable>,
}

#[derive(Debug, Deserialize)]
struct KpoeSyllable {
    time: f64,
    duration: f64,
    #[serde(default)]
    text: String,
    #[serde(rename = "isBackground", default)]
    is_background: bool,
}

async fn lyricsplus_get(req: &LyricsRequest) -> Result<Option<Lyrics>, reqwest::Error> {
    let title = search_title(&req.title);
    let mut q = vec![
        ("title", if title.is_empty() { req.title.clone() } else { title }),
        ("artist", req.artists.clone()),
    ];
    if let Some(album) = &req.album {
        q.push(("album", album.clone()));
    }
    if let Some(d) = req.duration.filter(|d| *d > 0.0) {
        q.push(("duration", format!("{}", d.round() as i64)));
    }
    let resp = crate::http::client()
        .get(LYRICSPLUS_URL)
        .query(&q)
        .header("User-Agent", LRCLIB_UA)
        .timeout(Duration::from_secs(8))
        .send()
        .await?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    Ok(kpoe_to_lyrics(resp.error_for_status()?.json().await?, req.duration))
}

/// KPOE into our lines, or `None` when it matched some other song. Its search strays: 我的驕傲 by
/// 容祖兒 (188s) came back as 跩跩, a 146s track off the album of that name. So the length has to
/// agree, within the tolerance the other catalogues get; without a length on either side it stands.
fn kpoe_to_lyrics(k: Kpoe, ours: Option<f64>) -> Option<Lyrics> {
    let theirs = k.metadata.total_duration.as_deref().and_then(parse_ttml_time);
    if let (Some(a), Some(b)) = (ours.filter(|d| *d > 0.0), theirs) {
        if (a - b as f64 / 1000.0).abs() > MATCH_TOLERANCE_SECS {
            return None;
        }
    }
    let declared = k.metadata.agents.as_object().into_iter().flatten();
    let kind = |a: &serde_json::Value| a["type"].as_str().unwrap_or_default().to_owned();
    let agents = Agents::new(declared.map(|(id, a)| (id.clone(), kind(a))).collect());
    let word_timed = k.kind == "Word";
    let words = |s: &[KpoeSyllable]| {
        (word_timed && !s.is_empty()).then(|| {
            s.iter()
                .map(|w| LyricWord {
                    text: w.text.clone(),
                    start_ms: w.time as u64,
                    end_ms: (w.time + w.duration) as u64,
                    bg: w.is_background,
                })
                .collect()
        })
    };
    let lines = k
        .lyrics
        .into_iter()
        .map(|l| {
            // Apple repeats a Latin line verbatim as its own reading.
            let reading = l
                .transliteration
                .filter(|r| !r.text.trim().is_empty() && r.text.trim() != l.text.trim());
            LyricLine {
                time_ms: Some(l.time as u64),
                end_time_ms: Some((l.time + l.duration) as u64),
                words: words(&l.syllabus),
                romanized_words: reading.as_ref().and_then(|r| words(&r.syllabus)),
                romanized: reading.map(|r| r.text),
                text: l.text,
                agent: l.element["singer"].as_str().and_then(|id| agents.of(id)),
                ..Default::default()
            }
        })
        .collect();
    from_parsed("LyricsPlus", lines)
}

/// How far a search hit's length may sit from the track we're actually playing. Same tolerance the
/// LRCLIB search above uses, for the same reason.
const MATCH_TOLERANCE_SECS: f64 = 5.0;

/// Pick the search hit closest in length to what we're playing, rejecting anything further off than
/// `MATCH_TOLERANCE_SECS`.
///
/// The three providers below rank remixes, live cuts and radio edits right next to the original
/// (Kugou's top hit for "Shape of You" is a 263s edit of a 233s song, and Netease ranks a 231s
/// remix second), so taking whatever came back first plays lyrics seconds out of step with the
/// audio. Closest-match rather than first-within-tolerance matters: the remix is often inside the
/// window too, and only the distance separates it from the real cut.
///
/// With no length on our side there is nothing to check, so the first hit stands. A candidate whose
/// own length is missing ranks last but is not dropped — if a provider renames the field we want
/// degraded matching, not a provider that silently returns nothing.
fn best_by_duration<T>(
    ours: Option<f64>,
    cands: &[T],
    secs: impl Fn(&T) -> Option<f64>,
) -> Option<&T> {
    let Some(ours) = ours.filter(|d| *d > 0.0) else {
        return cands.first();
    };
    cands
        .iter()
        .map(|c| (secs(c).map_or(f64::INFINITY, |d| (d - ours).abs()), c))
        .filter(|(d, _)| *d <= MATCH_TOLERANCE_SECS || d.is_infinite())
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, c)| c)
}

/// Netease Cloud Music provider (supports LRC, word timestamps, & translations)
async fn netease_get(req: &LyricsRequest) -> Result<Option<Lyrics>, reqwest::Error> {
    let query = format!("{} {}", req.title, req.artists);
    // POST `/api/search/get`, not GET `/api/search/get/web`: the latter now answers with an
    // encrypted hex blob instead of JSON, which parsed to "no hit" and left this provider dead.
    let resp = get_json(
        crate::http::client()
            .post("https://music.163.com/api/search/get")
            .form(&[("s", query.as_str()), ("type", "1"), ("limit", "5"), ("offset", "0")])
            .header("User-Agent", LRCLIB_UA)
            .header("Referer", "https://music.163.com/"),
    )
    .await?;

    let songs = resp
        .pointer("/result/songs")
        .and_then(|v| v.as_array())
        .map(|v| v.as_slice())
        .unwrap_or_default();
    // Netease reports track length in milliseconds.
    let hit =
        best_by_duration(req.duration, songs, |s| Some(s.get("duration")?.as_f64()? / 1000.0));
    let Some(id) = hit.and_then(|s| s.get("id")).and_then(|v| v.as_u64()) else {
        return Ok(None);
    };

    let l_resp = get_json(
        crate::http::client()
            .get(format!("https://music.163.com/api/song/lyric?id={id}&lv=1&kv=1&tv=-1"))
            .header("User-Agent", LRCLIB_UA)
            .header("Referer", "https://music.163.com/"),
    )
    .await?;

    let lrc_str = l_resp.pointer("/lrc/lyric").and_then(|v| v.as_str());
    let klyric_str = l_resp.pointer("/klyric/lyric").and_then(|v| v.as_str());
    let tlyric_str = l_resp.pointer("/tlyric/lyric").and_then(|v| v.as_str());

    if let Some(lrc) = lrc_str {
        let mut lines = parse_lrc_or_ttml(lrc);
        if let Some(klrc) = klyric_str {
            let klines = parse_lrc_or_ttml(klrc);
            lines = lrc_mux(lines, klines);
        }
        if let Some(tlrc) = tlyric_str {
            let tlines = parse_lrc(tlrc);
            for l in &mut lines {
                if let Some(t_time) = l.time_ms {
                    if let Some(tl) = tlines.iter().find(|t| t.time_ms == Some(t_time)) {
                        if !tl.text.trim().is_empty() {
                            l.translation = Some(tl.text.clone());
                        }
                    }
                }
            }
        }
        return Ok(from_parsed("Netease Cloud Music", lines));
    }
    Ok(None)
}

/// QQ Music provider. `client_search_cp`, the search this used to call, answers 500 to everything
/// (seen 2026-09-27), and the desktop search now wants a signed request. The search box's
/// suggestions still answer, but carry no lengths, so one batch song-detail call fetches those for
/// the duration match.
async fn qqmusic_get(req: &LyricsRequest) -> Result<Option<Lyrics>, reqwest::Error> {
    let qq = |url: String| {
        crate::http::client()
            .get(url)
            .header("User-Agent", LRCLIB_UA)
            .header("Referer", "https://y.qq.com/")
    };
    let query = format!("{} {}", req.title, req.artists);
    let found = get_json(qq(format!(
        "https://c.y.qq.com/splcloud/fcgi-bin/smartbox_new.fcg?format=json&key={}",
        urlencoding::encode(&query)
    )))
    .await?;
    let mids: Vec<&str> = found
        .pointer("/data/song/itemlist")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|s| s.get("mid")?.as_str())
        .collect();
    if mids.is_empty() {
        return Ok(None);
    }
    let detail = get_json(qq(format!(
        "https://c.y.qq.com/v8/fcg-bin/fcg_play_single_song.fcg?format=json&songmid={}",
        mids.join(",")
    )))
    .await?;
    let songs = detail.get("data").and_then(|v| v.as_array()).map(|v| v.as_slice());
    // QQ reports track length in whole seconds, as `interval`.
    let hit =
        best_by_duration(req.duration, songs.unwrap_or_default(), |s| s.get("interval")?.as_f64());
    let Some(mid) = hit.and_then(|s| s.get("mid")).and_then(|v| v.as_str()) else {
        return Ok(None);
    };

    let l_resp = get_json(qq(format!(
        "https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg?songmid={mid}&format=json&nobase64=1"
    )))
    .await?;

    let mut lyric_raw = l_resp.get("lyric").and_then(|v| v.as_str()).unwrap_or("");
    let decoded;
    if let Ok(bytes) = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, lyric_raw)
    {
        if let Ok(s) = String::from_utf8(bytes) {
            decoded = s;
            lyric_raw = &decoded;
        }
    }
    Ok(from_parsed("QQ Music", parse_lrc_or_ttml(lyric_raw)))
}

/// Kugou provider
async fn kugou_get(req: &LyricsRequest) -> Result<Option<Lyrics>, reqwest::Error> {
    let query = format!("{} {}", req.title, req.artists);
    let resp = get_json(crate::http::client().get(format!(
        "https://songsearch.kugou.com/song_search_v2?keyword={}&page=1&pagesize=5",
        urlencoding::encode(&query)
    )))
    .await?;

    let songs = resp
        .pointer("/data/lists")
        .and_then(|v| v.as_array())
        .map(|v| v.as_slice())
        .unwrap_or_default();
    // Kugou reports track length in whole seconds, as `Duration`.
    let hit = best_by_duration(req.duration, songs, |s| s.get("Duration")?.as_f64());
    let Some(h) = hit.and_then(|s| s.get("FileHash")).and_then(|v| v.as_str()) else {
        return Ok(None);
    };

    // `hash=`, not `h=`: the latter is not a parameter this endpoint knows, so it answered
    // "paramter_error: empty hash and keyword" for every track and the provider never returned
    // anything at all.
    let krc_resp = get_json(
        crate::http::client()
            .get(format!("https://krcs.kugou.com/search?ver=1&man=yes&client=mobi&hash={h}")),
    )
    .await?;

    let id = krc_resp.pointer("/candidates/0/id").and_then(|v| v.as_str());
    let accesskey = krc_resp.pointer("/candidates/0/accesskey").and_then(|v| v.as_str());
    let (Some(id_str), Some(key_str)) = (id, accesskey) else {
        return Ok(None);
    };

    let dl_resp = get_json(crate::http::client().get(format!(
        "https://lyrics.kugou.com/download?ver=1&client=pc&id={id_str}&accesskey={key_str}&fmt=lrc"
    )))
    .await?;

    let b64_content = dl_resp.get("content").and_then(|v| v.as_str()).unwrap_or("");
    if let Ok(bytes) =
        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64_content)
    {
        if let Ok(lrc_str) = String::from_utf8(bytes) {
            return Ok(from_parsed("Kugou", parse_lrc_or_ttml(&lrc_str)));
        }
    }
    Ok(None)
}

// --- TTML / AAML / eLRC Parsing & LRCMux ----------------------------------------------------

fn parse_time_val(v: &serde_json::Value) -> Option<u64> {
    if let Some(f) = v.as_f64() {
        if f < 500.0 {
            Some((f * 1000.0) as u64)
        } else {
            Some(f as u64)
        }
    } else if let Some(u) = v.as_u64() {
        if u < 500 {
            Some(u * 1000)
        } else {
            Some(u)
        }
    } else if let Some(s) = v.as_str() {
        if let Ok(f) = s.parse::<f64>() {
            if f < 500.0 {
                Some((f * 1000.0) as u64)
            } else {
                Some(f as u64)
            }
        } else {
            None
        }
    } else {
        None
    }
}

fn parse_lrc_or_ttml(text: &str) -> Vec<LyricLine> {
    let trimmed = text.trim();

    // 1. JSON Array / KPOE / LyricsPlus format
    if (trimmed.starts_with('[') || trimmed.starts_with('{'))
        && (trimmed.contains("\"text\"")
            || trimmed.contains("\"time\"")
            || trimmed.contains("\"words\"")
            || trimmed.contains("\"start\"")
            || trimmed.contains("\"startTime\""))
    {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
            let mut out = Vec::new();
            let arr_opt = val
                .as_array()
                .or_else(|| val.get("lyrics").and_then(|v| v.as_array()))
                .or_else(|| val.get("lines").and_then(|v| v.as_array()))
                .or_else(|| val.get("element").and_then(|v| v.as_array()));
            if let Some(arr) = arr_opt {
                for item in arr {
                    let line_text = item
                        .get("text")
                        .or_else(|| item.get("words"))
                        .or_else(|| item.get("line"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let time_val = item
                        .get("time")
                        .or_else(|| item.get("startTime"))
                        .or_else(|| item.get("start"))
                        .or_else(|| item.get("t"))
                        .and_then(parse_time_val);

                    // Parse inner word array if present
                    let mut words = Vec::new();
                    if let Some(w_arr) = item.get("words").and_then(|v| v.as_array()) {
                        for w in w_arr {
                            let w_text = w
                                .get("text")
                                .or_else(|| w.get("word"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let w_start = w
                                .get("startTime")
                                .or_else(|| w.get("start"))
                                .or_else(|| w.get("time"))
                                .and_then(parse_time_val)
                                .or(time_val);
                            let w_end = w
                                .get("endTime")
                                .or_else(|| w.get("end"))
                                .and_then(parse_time_val)
                                .or_else(|| w_start.map(|s| s + 500));
                            if let (Some(b), Some(e)) = (w_start, w_end) {
                                words.push(LyricWord {
                                    text: w_text,
                                    start_ms: b,
                                    end_ms: e,
                                    bg: false,
                                });
                            }
                        }
                    }

                    if !line_text.is_empty() || time_val.is_some() {
                        out.push(LyricLine {
                            time_ms: time_val,
                            end_time_ms: None,
                            text: line_text,
                            words: if !words.is_empty() { Some(words) } else { None },
                            ..Default::default()
                        });
                    }
                }
                if !out.is_empty() {
                    out.sort_by_key(|l| l.time_ms);
                    return out;
                }
            }
        }
    }

    // 2. TTML / AAML XML
    if trimmed.starts_with('<') || trimmed.contains("<p ") || trimmed.contains("<tt") {
        let ttml_lines = parse_ttml_aaml(trimmed);
        if !ttml_lines.is_empty() {
            return ttml_lines;
        }
    }

    // 3. LRC / eLRC
    parse_elrc(text)
}

/// A lyric's singers as its source declares them, by the ids `LyricLine::agent` has. A source is
/// free to call its group `v3` or `group`: the type says what it is, not the id.
struct Agents(Vec<(String, String)>);

impl Agents {
    /// From the (id, type) of each.
    fn new(declared: Vec<(String, String)>) -> Self {
        let taken: Vec<String> = declared.iter().map(|(id, _)| id.clone()).collect();
        let mut free = (1..).map(|n| format!("v{n}")).filter(|v| !taken.contains(v));
        let name = |(id, kind): (String, String)| {
            let ours = if kind == "group" {
                "v1000".to_owned()
            } else if numbered(&id) {
                id.clone()
            } else {
                free.next().unwrap_or_default()
            };
            (id, ours)
        };
        Agents(declared.into_iter().map(name).collect())
    }

    /// From a TTML head: `<ttm:agent type="person" xml:id="v1"/>`.
    fn of_ttml(xml: &str) -> Self {
        let tags = xml.split("<ttm:agent").skip(1).filter_map(|t| t.split('>').next());
        let attr = |tag: &str, name| parse_xml_attr(tag, name);
        Agents::new(
            tags.filter_map(|t| Some((attr(t, "id")?, attr(t, "type").unwrap_or_default())))
                .collect(),
        )
    }

    fn of(&self, id: &str) -> Option<String> {
        match self.0.iter().find(|(theirs, _)| theirs == id) {
            Some((_, ours)) => Some(ours.clone()),
            None => numbered(id).then(|| id.to_owned()),
        }
    }
}

/// `v` and one to four digits, all the lyrics view and our own service take.
fn numbered(id: &str) -> bool {
    id.strip_prefix('v')
        .is_some_and(|n| (1..=4).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
}

/// TTML and Apple Music AAML XML parser
fn parse_ttml_aaml(xml: &str) -> Vec<LyricLine> {
    let readings = ttml_transliterations(xml);
    let agents = Agents::of_ttml(xml);
    // The singer of the `<div>` the lines are in, for those that name none.
    let mut section: Option<String> = None;
    let mut lines = Vec::new();
    let mut pos = 0;
    while let Some(p_start) = xml[pos..].find("<p") {
        let abs_p_start = pos + p_start;
        let Some(p_tag_end) = xml[abs_p_start..].find('>') else {
            break;
        };
        let abs_p_tag_end = abs_p_start + p_tag_end;
        let p_tag_str = &xml[abs_p_start..abs_p_tag_end + 1];

        let Some(p_close) = xml[abs_p_tag_end..].find("</p>") else {
            break;
        };
        let abs_p_close = abs_p_tag_end + p_close;
        let inner_str = &xml[abs_p_tag_end + 1..abs_p_close];

        if let Some((_, div)) = xml[pos..abs_p_start].rsplit_once("<div") {
            section = parse_xml_attr(div.split('>').next().unwrap_or_default(), "agent");
        }
        pos = abs_p_close + 4;

        let line_begin = parse_xml_attr(p_tag_str, "begin").and_then(|s| parse_ttml_time(&s));
        let line_end = parse_xml_attr(p_tag_str, "end").and_then(|s| parse_ttml_time(&s));
        let (full_text, words) = parse_ttml_spans(inner_str, line_begin, line_end);

        if !full_text.is_empty() || line_begin.is_some() {
            let reading = parse_xml_attr(p_tag_str, "itunes:key")
                .and_then(|k| readings.iter().find(|(key, ..)| *key == k))
                // Apple repeats a Latin line verbatim as its own reading.
                .filter(|(_, text, _)| *text != full_text);
            lines.push(LyricLine {
                time_ms: line_begin,
                end_time_ms: line_end,
                text: full_text,
                words,
                romanized: reading.map(|(_, text, _)| text.clone()),
                romanized_words: reading.and_then(|(.., w)| w.clone()),
                agent: parse_xml_attr(p_tag_str, "agent")
                    .or_else(|| section.clone())
                    .and_then(|id| agents.of(&id)),
                ..Default::default()
            });
        }
    }
    lines.sort_by_key(|l| l.time_ms);
    lines
}

/// The text of one `<p>` (or `<text>`) and its timed `<span>`s. Text between spans, the spaces
/// that separate words, is appended to the word before it. Apple wraps background vocals in a
/// `<span ttm:role="x-bg">` around timed spans of their own, which overlap the lead's.
fn parse_ttml_spans(
    inner_str: &str,
    line_begin: Option<u64>,
    line_end: Option<u64>,
) -> (String, Option<Vec<LyricWord>>) {
    let mut words: Vec<LyricWord> = Vec::new();
    let mut span_pos = 0;
    let mut plain_text_buf = String::new();
    // Inside an `x-bg` span: its `</span>` turns up between two words, where it ends.
    let mut in_bg = false;
    // Text on the wrapper before its first word, a `(`, opens the next word, not the lead's.
    let mut prefix = String::new();

    while let Some(s_start) = inner_str[span_pos..].find("<span") {
        let abs_s_start = span_pos + s_start;
        let Some(s_tag_end) = inner_str[abs_s_start..].find('>') else {
            break;
        };
        let abs_s_tag_end = abs_s_start + s_tag_end;
        let s_tag_str = &inner_str[abs_s_start..abs_s_tag_end + 1];

        let between = &inner_str[span_pos..abs_s_start];
        in_bg &= !between.contains("</span>");
        let before = strip_xml_tags(between);
        if !before.is_empty() {
            plain_text_buf.push_str(&before);
            match words.last_mut() {
                Some(last_w) if !in_bg || last_w.bg => last_w.text.push_str(&before),
                _ => prefix.push_str(&before),
            }
        }

        let Some(s_close) = inner_str[abs_s_tag_end..].find("</span>") else {
            break;
        };
        let abs_s_close = abs_s_tag_end + s_close;
        let content = &inner_str[abs_s_tag_end + 1..abs_s_close];
        let bg = in_bg || parse_xml_attr(s_tag_str, "role").as_deref() == Some("x-bg");
        if bg && !in_bg && content.contains("<span") {
            // The wrapper: its words are the spans inside it.
            in_bg = true;
            span_pos = abs_s_tag_end + 1;
            continue;
        }
        let w_text = strip_xml_tags(content);

        let w_begin =
            parse_xml_attr(s_tag_str, "begin").and_then(|s| parse_ttml_time(&s)).or(line_begin);
        let w_end = parse_xml_attr(s_tag_str, "end").and_then(|s| parse_ttml_time(&s)).or(line_end);

        if let (Some(b), Some(e)) = (w_begin, w_end) {
            if !w_text.is_empty() {
                let text = std::mem::take(&mut prefix).trim_start().to_owned() + &w_text;
                words.push(LyricWord { text, start_ms: b, end_ms: e, bg });
            }
        }
        plain_text_buf.push_str(&w_text);
        span_pos = abs_s_close + 7;
    }

    if span_pos < inner_str.len() {
        let rest = strip_xml_tags(&inner_str[span_pos..]);
        plain_text_buf.push_str(&rest);
        // A `)` closing the line's last wrapper.
        if let Some(last_w) = words.last_mut() {
            last_w.text.push_str(rest.trim_end());
        }
    }

    (plain_text_buf.trim().to_string(), (!words.is_empty()).then_some(words))
}

/// Apple's pronunciation lines (#202), keyed by the `itunes:key` of the line they read:
/// `<transliteration xml:lang="ja-Latn"><text for="L1"><span begin=…>yume</span> …</text>`.
/// Human-written and timed to the same syllables as the original, so they beat anything
/// `romanize` can produce. Empty when the TTML has none, which is most of them.
fn ttml_transliterations(xml: &str) -> Vec<(String, String, Option<Vec<LyricWord>>)> {
    let Some(start) = xml.find("<transliteration ") else {
        return Vec::new();
    };
    let block = &xml[start..];
    let block = &block[..block.find("</transliteration>").unwrap_or(block.len())];
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(t) = block[pos..].find("<text ") {
        let tag_start = pos + t;
        let Some(tag_len) = block[tag_start..].find('>') else { break };
        let tag_end = tag_start + tag_len;
        let Some(close) = block[tag_end..].find("</text>") else { break };
        let inner = &block[tag_end + 1..tag_end + close];
        pos = tag_end + close;
        if let Some(key) = parse_xml_attr(&block[tag_start..=tag_end], "for") {
            let (text, words) = parse_ttml_spans(inner, None, None);
            // Every line with this key gets a copy, so one endless reading would fill the memory.
            if !text.is_empty() && text.len() <= FILE_MAX_LINE_BYTES {
                out.push((key, text, words));
            }
        }
    }
    out
}

/// Enhanced LRC: `[00:10.50]<00:10.50>Hello <00:11.20>world <00:12.00>`. An inline tag is when the
/// word after it starts, so a word runs to the next tag, and text before the first tag starts with
/// the line. The last word ends at a closing tag when there is one, else at the next line's cue,
/// held to a few seconds so an instrumental break doesn't stretch it across the gap.
fn parse_elrc(lrc: &str) -> Vec<LyricLine> {
    /// How long a last word with nothing to end it may run.
    const LAST_WORD_MAX_MS: u64 = 3000;
    let mut lines = parse_lrc(lrc);
    for line in &mut lines {
        let Some(start) = line.time_ms.filter(|_| line.text.contains('<')) else { continue };
        // (start, text) runs, split at every tag that reads as a time.
        let mut runs: Vec<(u64, String)> = vec![(start, String::new())];
        let mut rest = line.text.as_str();
        while let Some(open) = rest.find('<') {
            let run = &mut runs.last_mut().unwrap().1;
            run.push_str(&rest[..open]);
            let after = &rest[open + 1..];
            let tag = after.find('>').and_then(|end| Some((end, parse_lrc_time(&after[..end])?)));
            match tag {
                Some((end, ms)) => {
                    runs.push((ms, String::new()));
                    rest = &after[end + 1..];
                }
                None => {
                    run.push('<');
                    rest = after;
                }
            }
        }
        runs.last_mut().unwrap().1.push_str(rest);
        if runs.len() == 1 {
            continue; // no timing tags, just a `<` in the text
        }
        let words: Vec<LyricWord> = runs
            .iter()
            .enumerate()
            .filter(|(_, (_, text))| !text.is_empty())
            .map(|(i, (ms, text))| LyricWord {
                text: text.clone(),
                start_ms: *ms,
                end_ms: runs.get(i + 1).map_or(u64::MAX, |r| r.0),
                bg: false,
            })
            .collect();
        line.text = words.iter().map(|w| w.text.as_str()).collect::<String>().trim().to_owned();
        line.words = (!words.is_empty()).then_some(words);
    }
    for i in 0..lines.len() {
        let next = lines.get(i + 1).and_then(|l| l.time_ms).unwrap_or(u64::MAX);
        if let Some(w) = lines[i].words.as_mut().and_then(|w| w.last_mut()) {
            if w.end_ms == u64::MAX {
                w.end_ms = next.min(w.start_ms + LAST_WORD_MAX_MS).max(w.start_ms);
            }
        }
    }
    lines
}

/// LRCMux multiplexer: merges line lyrics with word timing or translations
fn lrc_mux(mut primary: Vec<LyricLine>, word_source: Vec<LyricLine>) -> Vec<LyricLine> {
    if word_source.is_empty() {
        return primary;
    }
    for p in &mut primary {
        let Some(p_time) = p.time_ms else {
            continue;
        };
        let best = word_source.iter().find(|ws| {
            if let Some(ws_time) = ws.time_ms {
                (p_time as i64 - ws_time as i64).abs() <= 800
            } else {
                false
            }
        });
        if let Some(ws) = best {
            if p.words.is_none() && ws.words.is_some() {
                p.words = ws.words.clone();
            }
            if p.translation.is_none() && ws.translation.is_some() {
                p.translation = ws.translation.clone();
            }
            if p.end_time_ms.is_none() && ws.end_time_ms.is_some() {
                p.end_time_ms = ws.end_time_ms;
            }
        }
    }
    primary
}

fn parse_ttml_time(s: &str) -> Option<u64> {
    let s = s.trim();
    if let Some(rest) = s.strip_suffix("ms") {
        return rest.parse::<u64>().ok();
    }
    if let Some(rest) = s.strip_suffix('s') {
        let secs: f64 = rest.parse().ok()?;
        return Some((secs * 1000.0) as u64);
    }
    if s.contains(':') {
        let parts: Vec<&str> = s.split(':').collect();
        if parts.len() == 3 {
            let h: u64 = parts[0].parse().ok()?;
            let m: u64 = parts[1].parse().ok()?;
            let secs: f64 = parts[2].parse().ok()?;
            return Some((h * 3600 + m * 60) * 1000 + (secs * 1000.0) as u64);
        } else if parts.len() == 2 {
            let m: u64 = parts[0].parse().ok()?;
            let secs: f64 = parts[1].parse().ok()?;
            return Some(m * 60 * 1000 + (secs * 1000.0) as u64);
        }
    }
    let secs: f64 = s.parse().ok()?;
    Some((secs * 1000.0) as u64)
}

fn parse_xml_attr(tag: &str, attr: &str) -> Option<String> {
    let pattern = format!("{attr}=\"");
    if let Some(idx) = tag.find(&pattern) {
        let start = idx + pattern.len();
        let end = tag[start..].find('"')?;
        return Some(tag[start..start + end].to_string());
    }
    let pattern_single = format!("{attr}='");
    if let Some(idx) = tag.find(&pattern_single) {
        let start = idx + pattern_single.len();
        let end = tag[start..].find('\'')?;
        return Some(tag[start..start + end].to_string());
    }
    None
}

fn strip_xml_tags(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        if c == '<' {
            in_tag = true;
        } else if c == '>' {
            in_tag = false;
        } else if !in_tag {
            out.push(c);
        }
    }
    decode_xml_entities(&out)
}

/// `&apos;` and friends back into text (#695): Apple's TTML escapes every apostrophe. The five
/// XML names plus numeric references; anything else stays as written.
fn decode_xml_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let decoded = rest.bytes().take(11).position(|b| b == b';').and_then(|end| {
            let c = match &rest[1..end] {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                n => {
                    let n = n.strip_prefix('#')?;
                    let code = match n.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => n.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((c, end))
        });
        match decoded {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_videos_subtitles_are_its_lyrics_when_there_are_enough_of_them() {
        let cues = |n: u64| {
            (1..=n)
                .map(|i| innertube::Cue {
                    start_ms: i * 1000,
                    end_ms: i * 1000 + 900,
                    rows: vec![format!("lamp {i}"), "hums".into()],
                })
                .collect::<Vec<_>>()
        };
        let l = subtitle_lyrics(cues(8)).unwrap();
        assert!(l.synced && kept_on_video(&l));
        assert_eq!((l.lines[0].time_ms, l.lines[0].text.as_str()), (Some(1000), "lamp 1 hums"));
        assert!(subtitle_lyrics(cues(3)).is_none() && subtitle_lyrics(cues(900)).is_none());
    }

    #[test]
    fn ttml_decodes_entities() {
        let xml = r#"<tt><body><div><p begin="1.0" end="3.0"><span begin="1.0" end="2.0">I&apos;m</span> <span begin="2.0" end="3.0">R&amp;B &#8217;&#x2019; &bogus; &</span></p></div></body></tt>"#;
        let lines = parse_ttml_aaml(xml);
        assert_eq!(lines[0].text, "I'm R&B \u{2019}\u{2019} &bogus; &");
        assert_eq!(lines[0].words.as_ref().unwrap()[0].text, "I'm ");
    }

    /// The file `lrc.red/s/<isrc>.lrc` answers with: metadata tags, a cue per line, and a
    /// `<mm:ss.cc>` tag at every word of a word-timed one, closing the last word as well.
    #[test]
    fn lrcred_reads_its_enhanced_lrc() {
        let lrc = concat!(
            "[ti:Never Gonna Give You Up]\n[ar:Rick Astley]\n[length:03:34]\n\n",
            "[00:18.83]<00:18.83>We're <00:19.09>no <00:19.34>strangers <00:19.87>to ",
            "<00:20.12>love <00:22.09>\n",
            "[00:22.83]<00:22.83>You <00:23.06>know <00:23.57>the\n",
        );
        let l = from_parsed("Lrc.Red", parse_lrc_or_ttml(lrc)).expect("lines");
        assert_eq!(l.source, "Lrc.Red");
        assert!(l.synced);
        assert_eq!(l.lines.len(), 2, "the tags and the [length:] are not lines");
        assert_eq!(l.lines[0].text, "We're no strangers to love");
        let words = l.lines[0].words.as_ref().expect("word timing");
        assert_eq!(words.len(), 5, "the closing tag is no word of its own");
        assert_eq!(words[0].text, "We're ");
        assert_eq!((words[0].start_ms, words[0].end_ms), (18830, 19090));
        assert_eq!(words[4].text, "love ");
        assert_eq!(words[4].end_ms, 22090, "the closing tag ends the last word");
        assert_eq!(l.lines[1].text, "You know the");
        assert!(l.lines[1].words.is_some(), "a line without a closing tag still sweeps");
    }

    #[test]
    fn parses_basic_lrc() {
        let lrc = "[ar:Fleetwood Mac]\n[00:27.93] Listen to the wind blow\n[00:31.16] Watch the sun rise\n";
        let lines = parse_lrc(lrc);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].time_ms, Some(27930));
        assert_eq!(lines[0].text, "Listen to the wind blow");
        assert_eq!(lines[1].time_ms, Some(31160));
    }

    #[test]
    fn multi_timestamp_line_repeats() {
        let lines = parse_lrc("[00:10.00][01:10.00]la la la");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].time_ms, Some(10000));
        assert_eq!(lines[1].time_ms, Some(70000));
        assert!(lines.iter().all(|l| l.text == "la la la"));
    }

    #[test]
    fn keeps_bracketed_lyric_text_and_gap_lines() {
        let lines = parse_lrc("[00:05.5][Chorus] yeah\n[00:20.123]\n[00:30] plain seconds");
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].time_ms, Some(5500));
        assert_eq!(lines[0].text, "[Chorus] yeah");
        assert_eq!(lines[1].time_ms, Some(20123));
        assert_eq!(lines[1].text, "");
        assert_eq!(lines[2].time_ms, Some(30000));
    }

    #[test]
    fn plain_text_splits_lines() {
        let l = plain_from_text(Some("one\ntwo\n\nthree"), "LRCLIB").unwrap();
        assert!(!l.synced);
        assert_eq!(l.lines.len(), 4);
        assert_eq!(l.lines[2].text, "");
    }

    #[test]
    fn parses_ttml_aaml_word_timestamps() {
        let xml = r#"<tt><p begin="00:10.500" end="00:14.200"><span begin="00:10.500" end="00:11.200">Hello </span><span begin="00:11.200" end="00:12.100">world </span></p></tt>"#;
        let lines = parse_ttml_aaml(xml);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].time_ms, Some(10500));
        assert_eq!(lines[0].end_time_ms, Some(14200));
        assert_eq!(lines[0].text, "Hello world");
        let words = lines[0].words.as_ref().unwrap();
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].text, "Hello ");
        assert_eq!(words[0].start_ms, 10500);
        assert_eq!(words[0].end_ms, 11200);
    }

    /// Who sings each line, by what the head says each singer is: Unison's and LyricsPlus' groups
    /// are often `v3` (2026-12-29), and Composer's guide calls one `group`.
    #[test]
    fn singers_of_ttml_and_kpoe() {
        let ttml = |head: &str, body: &str| -> Vec<Option<String>> {
            let xml = format!("<tt><head>{head}</head><body>{body}</body></tt>");
            parse_ttml_aaml(&xml).into_iter().map(|l| l.agent).collect()
        };
        let p = |at: u8, agent: &str| format!(r#"<p begin="{at}.0" end="{at}.9"{agent}>la</p>"#);
        let (one, three) = (p(1, r#" ttm:agent="v1""#), p(3, r#" ttm:agent="v3""#));
        let head = r#"<ttm:agent xml:id="v1" type="person"><ttm:name>A</ttm:name></ttm:agent><ttm:agent type="group" xml:id="v3"/>"#;
        let got = |v: &[Option<&str>]| v.iter().map(|a| a.map(str::to_owned)).collect::<Vec<_>>();
        assert_eq!(ttml(head, &format!("{one}{three}")), got(&[Some("v1"), Some("v1000")]));
        assert_eq!(
            ttml("", &format!("{one}{three}")),
            got(&[Some("v1"), Some("v3")]),
            "undeclared"
        );
        let own = r#"<ttm:agent xml:id="lead" type="person"/><ttm:agent xml:id="v1" type="person"/><ttm:agent xml:id="group" type="group"/>"#;
        let body =
            [p(1, r#" ttm:agent="lead""#), one.replace("1.", "2."), p(3, r#" ttm:agent="group""#)];
        assert_eq!(ttml(own, &body.concat()), got(&[Some("v2"), Some("v1"), Some("v1000")]));
        // On the section instead of its lines, until the next section.
        let body = format!(
            r#"<div ttm:agent="v2">{}{}</div><div>{}</div>"#,
            p(1, ""),
            p(2, r#" ttm:agent="v1""#),
            p(4, "")
        );
        assert_eq!(ttml("", &body), got(&[Some("v2"), Some("v1"), None]));
        assert_eq!(ttml("", &p(1, r#" ttm:agent="nobody""#)), got(&[None]));

        let json = r#"{"type":"Line","metadata":{"agents":{"v1":{"type":"person","name":""},"v3":{"type":"group"}}},"lyrics":[
            {"time":1000,"duration":900,"text":"la","element":{"key":"L1","singer":"v1"}},
            {"time":2000,"duration":900,"text":"la","element":{"key":"L2","singer":"v3"}},
            {"time":3000,"duration":900,"text":"la","element":[]},
            {"time":4000,"duration":900,"text":"la"}]}"#;
        let l = kpoe_to_lyrics(serde_json::from_str(json).unwrap(), None).unwrap();
        let singers: Vec<_> = l.lines.into_iter().map(|l| l.agent).collect();
        assert_eq!(singers, got(&[Some("v1"), Some("v1000"), None, None]));
    }

    /// Apple's background vocals: an `x-bg` span around timed spans of their own, sung over the
    /// lead. Each word keeps its own time and the flag; the wrapper is no word.
    #[test]
    fn ttml_keeps_background_vocals() {
        let xml = r#"<tt><p begin="10.000" end="13.500"><span begin="10.000" end="10.400">Hold</span> <span begin="10.400" end="12.600">on</span> <span ttm:role="x-bg" begin="11.200" end="13.500"><span begin="11.200" end="12.000">(hold</span> <span begin="12.000" end="13.500">on)</span></span></p><p begin="14.000" end="15.000"><span begin="14.000" end="14.500">Go</span> <span ttm:role="x-bg" begin="14.200" end="15.000">(go)</span> <span begin="14.500" end="15.000">now</span></p></tt>"#;
        let lines = parse_ttml_aaml(xml);
        assert_eq!(lines[0].text, "Hold on (hold on)");
        let words = |i: usize| {
            lines[i]
                .words
                .as_ref()
                .unwrap()
                .iter()
                .map(|w| (w.text.as_str(), w.start_ms, w.end_ms, w.bg))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            words(0),
            [
                ("Hold ", 10000, 10400, false),
                ("on ", 10400, 12600, false),
                ("(hold ", 11200, 12000, true),
                ("on)", 12000, 13500, true)
            ]
        );
        // A background span with no words inside is one word, and the lead goes on after it.
        assert_eq!(
            words(1),
            [
                ("Go ", 14000, 14500, false),
                ("(go) ", 14200, 15000, true),
                ("now", 14500, 15000, false)
            ]
        );
    }

    /// Parentheses written on the `x-bg` wrapper, outside its timed spans, belong to the
    /// background words: not the lead word before them, and not lost at the end of the line.
    #[test]
    fn ttml_background_wrapper_keeps_its_parentheses() {
        let xml = r#"<tt><p begin="10.000" end="12.000"><span begin="10.000" end="10.500">Blue</span> <span begin="10.500" end="11.000">lamp</span> <span ttm:role="x-bg">(<span begin="11.000" end="12.000">echo</span>)</span></p><p begin="13.000" end="15.000"><span begin="13.000" end="13.500">Glass</span> <span ttm:role="x-bg">(<span begin="13.500" end="14.000">far</span>)</span> <span begin="14.000" end="15.000">tide</span></p></tt>"#;
        let lines = parse_ttml_aaml(xml);
        assert_eq!(lines[0].text, "Blue lamp (echo)");
        let words = |i: usize| {
            lines[i]
                .words
                .as_ref()
                .unwrap()
                .iter()
                .map(|w| (w.text.as_str(), w.bg))
                .collect::<Vec<_>>()
        };
        assert_eq!(words(0), [("Blue ", false), ("lamp ", false), ("(echo)", true)]);
        // In the middle of the line, the lead goes on after it.
        assert_eq!(words(1), [("Glass ", false), ("(far) ", true), ("tide", false)]);
    }

    #[test]
    fn kpoe_keeps_background_vocals() {
        let json = r#"{"type":"Word","lyrics":[{"time":0,"duration":2000,"text":"Hey (hey)","syllabus":[
            {"time":0,"duration":800,"text":"Hey "},{"time":500,"duration":1500,"text":"(hey)","isBackground":true}]}]}"#;
        let l = kpoe_to_lyrics(serde_json::from_str(json).unwrap(), None).unwrap();
        let bg: Vec<bool> = l.lines[0].words.as_ref().unwrap().iter().map(|w| w.bg).collect();
        assert_eq!(bg, [false, true]);
    }

    /// Apple's TTML as Boidu serves it (trimmed from "Lemon"): the reading sits in the head,
    /// keyed to the line by `itunes:key`, and a Latin line is repeated verbatim.
    #[test]
    fn keeps_apple_transliterations() {
        let xml = r#"<tt xmlns:itunes="http://music.apple.com/lyric-ttml-internal" xml:lang="ja"><head><metadata><iTunesMetadata><transliterations><transliteration xml:lang="ja-Latn"><text for="L1"><span begin="1.241" end="1.635" xmlns="http://www.w3.org/ns/ttml">yume</span> <span begin="1.635" end="2.152" xmlns="http://www.w3.org/ns/ttml">nara</span></text><text for="L2"><span begin="3.0" end="4.0">Hey</span></text></transliteration></transliterations></iTunesMetadata></metadata></head><body><div><p begin="1.241" end="2.152" itunes:key="L1"><span begin="1.241" end="1.635">夢</span><span begin="1.635" end="2.152">なら</span></p><p begin="3.0" end="4.0" itunes:key="L2"><span begin="3.0" end="4.0">Hey</span></p></div></body></tt>"#;
        let lines = parse_ttml_aaml(xml);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "夢なら");
        assert_eq!(lines[0].romanized.as_deref(), Some("yume nara"));
        let words = lines[0].romanized_words.as_ref().unwrap();
        assert_eq!((words[0].text.as_str(), words[0].start_ms), ("yume ", 1241));
        assert_eq!(lines[1].romanized, None);
    }

    /// A tag starts the word after it. Reading it as the end shifted the whole sweep a word early.
    #[test]
    fn parses_elrc_inline_word_timestamps() {
        let lrc = "[00:10.50]<00:10.50>Hello <00:11.20>world <00:12.00>\n[00:20.00]<00:20.00>next";
        let lines = parse_elrc(lrc);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].time_ms, Some(10500));
        assert_eq!(lines[0].text, "Hello world");
        let span = |w: &LyricWord| (w.text.clone(), w.start_ms, w.end_ms);
        let words: Vec<_> = lines[0].words.as_ref().unwrap().iter().map(span).collect();
        assert_eq!(words, [("Hello ".into(), 10500, 11200), ("world ".into(), 11200, 12000)]);
        // No closing tag: to the next line's cue, but never across a long break.
        let last = &lines[1].words.as_ref().unwrap()[0];
        assert_eq!((last.start_ms, last.end_ms), (20000, 23000));
    }

    #[test]
    fn elrc_keeps_non_ascii_text_intact() {
        // Text before the first tag starts with the line, and multi-byte text survives the split.
        let lines = parse_elrc("[00:12.00]私は<00:12.50>歌う\n[00:13.00]次");
        assert_eq!(lines[0].text, "私は歌う");
        let words = lines[0].words.as_ref().unwrap();
        assert_eq!(
            (words[0].text.as_str(), words[0].start_ms, words[0].end_ms),
            ("私は", 12000, 12500)
        );
        assert_eq!(
            (words[1].text.as_str(), words[1].start_ms, words[1].end_ms),
            ("歌う", 12500, 13000)
        );
        // A `<` that isn't a time stays text.
        assert_eq!(parse_elrc("[00:01.00]a <3 b")[0].text, "a <3 b");
    }

    #[test]
    fn from_parsed_derives_synced_from_the_lines() {
        // TTML with no `begin` parses to real lines carrying no cue. Declaring those synced is
        // what put the UI in a synced view whose highlight could never move.
        let untimed = parse_lrc_or_ttml("<tt><body><div><p>no timing here</p></div></body></tt>");
        assert!(!untimed.is_empty());
        assert!(!from_parsed("X", untimed).unwrap().synced);

        // Same for a JSON payload whose items carry text but no time.
        let json = parse_lrc_or_ttml(r#"[{"text":"one"},{"text":"two"}]"#);
        assert!(!json.is_empty());
        assert!(!from_parsed("X", json).unwrap().synced);

        let timed = parse_lrc_or_ttml("[00:01.00]one\n[00:02.00]two");
        assert!(from_parsed("X", timed).unwrap().synced);

        assert!(from_parsed("X", Vec::new()).is_none());
    }

    /// Real Kugou/Netease search shapes: the original is not first, and a remix sits inside the
    /// tolerance window, so only closest-match picks the right cut.
    #[test]
    fn onto_video_moves_lines_and_words_past_the_intro() {
        let seg = |start_ms, twin_start_ms, duration_ms| innertube::Segment {
            start_ms,
            twin_start_ms,
            duration_ms,
        };
        let word = |start_ms, end_ms| LyricWord { text: "a".into(), start_ms, end_ms, bg: false };
        let line = LyricLine {
            time_ms: Some(1000),
            end_time_ms: Some(1500),
            words: Some(vec![word(1000, 1500)]),
            romanized_words: Some(vec![word(1000, 1500)]),
            ..Default::default()
        };
        let song = Lyrics {
            synced: true,
            lines: vec![line, LyricLine::simple(Some(15_000), "cut".into())],
            limusic_id: Some("song".into()),
            revision: Some(7),
            ..Default::default()
        };
        // A 5.477 s intro, then the song plays on, except 10..20 s of it the video drops.
        let v = onto_video(song, &[seg(0, 5477, 10_000), seg(20_000, 15_477, 100_000)]);
        let l = &v.lines[0];
        assert_eq!((l.time_ms, l.end_time_ms), (Some(6477), Some(6977)));
        let w = &l.words.as_ref().unwrap()[0];
        assert_eq!((w.start_ms, w.end_ms), (6477, 6977));
        assert_eq!(l.romanized_words.as_ref().unwrap()[0].start_ms, 6477);
        // A line the video cut waits for where the song picks up again.
        assert_eq!(v.lines[1].time_ms, Some(15_477));
        // Votes and edits on the video are the video's, not the song's lyric's.
        assert_eq!((v.limusic_id, v.revision), (None, None));
    }

    #[test]
    fn best_by_duration_skips_remixes_and_wrong_cuts() {
        let secs = |t: &(f64, &str)| Some(t.0);
        // Kugou's actual top hit for "Shape of You" is a 263s edit of a 233s song.
        let kugou = [(263.0, "wrong cut"), (251.0, "dj edit"), (233.0, "original")];
        assert_eq!(best_by_duration(Some(233.0), &kugou, secs).unwrap().1, "original");
        // Netease ranks a 231s remix second; both are within 5s, distance breaks the tie.
        let netease = [(233.7, "original"), (231.2, "stormzy remix")];
        assert_eq!(best_by_duration(Some(233.0), &netease, secs).unwrap().1, "original");
        // Nothing close enough beats a wrong answer.
        assert!(best_by_duration(Some(233.0), &kugou[..2], secs).is_none());
        // No length on our side: nothing to check, first hit stands.
        assert_eq!(best_by_duration(None, &kugou, secs).unwrap().1, "wrong cut");
        // A hit with no length of its own still gets used rather than silently dropped.
        let unknown = [(0.0, "no duration")];
        let none = |_: &(f64, &str)| None;
        assert_eq!(best_by_duration(Some(233.0), &unknown, none).unwrap().1, "no duration");
    }

    #[test]
    fn provider_order_keeps_the_users_order_and_adds_new_ones() {
        let ids = |o: Vec<(&str, bool)>| {
            o.iter()
                .map(|(id, on)| format!("{}{id}", if *on { "" } else { "-" }))
                .collect::<Vec<_>>()
                .join(",")
        };
        assert_eq!(ids(provider_order(None)), PROVIDERS.join(","));
        // Unknown and repeated ids are dropped; the ones it doesn't name follow, switched on.
        assert_eq!(
            ids(provider_order(Some("lrclib, -unison,boidu,gone,lrclib"))),
            "limusic,lrclib,-unison,lyricsplus,lrcred,youtube,netease,qq,kugou"
        );
        // Named, Limusic stays where the user put it, on or off.
        assert_eq!(
            ids(provider_order(Some("lrclib,limusic,unison"))),
            "lrclib,limusic,unison,lyricsplus,lrcred,youtube,netease,qq,kugou"
        );
        assert_eq!(
            ids(provider_order(Some("unison,-limusic"))),
            "unison,-limusic,lyricsplus,lrcred,lrclib,youtube,netease,qq,kugou"
        );
        // Every source off stays every source off when a release adds one, Limusic included.
        assert_eq!(
            ids(provider_order(Some("-unison,-lyricsplus,-lrclib,-youtube,-netease,-qq,-kugou"))),
            "-limusic,-unison,-lyricsplus,-lrclib,-youtube,-netease,-qq,-kugou,-lrcred"
        );
    }

    /// The server's answer with singers (`agent`), background vocals (`bg`) and an `origin` this
    /// app has never heard of: all must parse. Attribution names the mirrored provider.
    #[test]
    fn limusic_answer_keeps_singers_and_ignores_what_it_does_not_know() {
        let json = |origin: &str| {
            format!(
                r#"{{"video_id":"FkxEE7wZ83c","origin":"{origin}","revision":3,"lines":[
                {{"time_ms":1000,"end_time_ms":2500,"text":"Baby love","agent":"v1","words":[
                  {{"text":"Baby ","start_ms":1000,"end_ms":1500,"bg":false}},
                  {{"text":"love","start_ms":1500,"end_ms":2500,"bg":true}}]}},
                {{"time_ms":3000,"text":"(oh)","agent":"v2","romanized":"oh"}}],
                "singers":{{"v1":"Lady Gaga"}}}}"#
            )
        };
        let read = |origin: &str| {
            let a = serde_json::from_str::<LimusicAnswer>(&json(origin)).unwrap();
            limusic_to_lyrics(a).unwrap()
        };
        let l = read("community");
        assert!(l.synced);
        assert_eq!(l.source, "Limusic");
        assert_eq!(l.lines.len(), 2);
        assert_eq!(l.lines[0].words.as_ref().unwrap()[1].end_ms, 2500);
        assert_eq!(l.lines[1].romanized.as_deref(), Some("oh"));
        assert_eq!(l.lines[0].agent.as_deref(), Some("v1"));
        let words = l.lines[0].words.as_ref().unwrap();
        assert!(!words[0].bg && words[1].bg);
        assert_eq!(l.via, None);
        // The names come through, and go into the cache with the lyric.
        assert_eq!(l.singers.get("v1").map(String::as_str), Some("Lady Gaga"));
        let cached = serde_json::to_value(&l).unwrap();
        assert_eq!(cached["singers"]["v1"], "Lady Gaga");
        let back: Lyrics = serde_json::from_value(cached).unwrap();
        assert_eq!(back.singers, l.singers);
        let boidu = read("boidu");
        assert_eq!((boidu.source.as_str(), boidu.via.as_deref()), ("Limusic", Some("Boidu")));
        assert_eq!(read("unison").via.as_deref(), Some("Unison"));
        assert_eq!(read("lyricsplus").via.as_deref(), Some("LyricsPlus"));
        assert_eq!(read("something-new").via, None);
        assert_eq!(l.revision, Some(3));
        assert!(l.authors.is_empty(), "no authors in the answer, none kept");
        let credited: LimusicAnswer = serde_json::from_str(
            r#"{"origin":"community","revision":4,"authors":["carla","","moss_fern","a","b","c","d"],
            "lines":[{"time_ms":1,"text":"x","words":[{"text":"x","start_ms":1,"end_ms":9}]}]}"#,
        )
        .unwrap();
        let l = limusic_to_lyrics(credited).unwrap();
        assert_eq!(l.authors, ["carla", "moss_fern", "a", "b", "c"], "five at most, no blanks");
        assert!(l.singers.is_empty(), "no names in the answer, none kept");
        assert!(serde_json::to_value(&l).unwrap().get("singers").is_none(), "nor cached");
        let json = serde_json::to_string(&l).unwrap();
        assert_eq!(serde_json::from_str::<Lyrics>(&json).unwrap().authors, l.authors, "cached");
        let empty = LimusicAnswer { origin: "community".into(), ..Default::default() };
        assert!(limusic_to_lyrics(empty).is_none());
        let marked: LimusicAnswer = serde_json::from_str(
            r#"{"origin":"community","revision":5,"authors":["carla"],"lines":[],"instrumental":true}"#,
        )
        .unwrap();
        let l = limusic_to_lyrics(marked).unwrap();
        assert!(l.instrumental && l.lines.is_empty() && settles(&l, true));
        assert_eq!((l.source.as_str(), l.revision, l.authors.len()), ("Limusic", Some(5), 1));
    }

    /// `agent` and `bg` came later than the lyrics cache: what is stored without them still reads,
    /// and a lyric that has neither is written exactly as it was before they existed.
    #[test]
    fn agent_and_bg_default_when_missing_and_are_skipped_when_empty() {
        let old = r#"{"time_ms":1000,"text":"Baby love","words":[{"text":"Baby ","start_ms":1000,"end_ms":1500}]}"#;
        let line: LyricLine = serde_json::from_str(old).unwrap();
        assert_eq!(line.agent, None);
        assert!(!line.words.as_ref().unwrap()[0].bg);
        assert_eq!(serde_json::to_string(&line).unwrap(), old);

        let new = r#"{"time_ms":1000,"text":"oh","words":[{"text":"oh","start_ms":1000,"end_ms":1500,"bg":true}],"agent":"v2"}"#;
        let line: LyricLine = serde_json::from_str(new).unwrap();
        assert_eq!(line.agent.as_deref(), Some("v2"));
        assert!(line.words.as_ref().unwrap()[0].bg);
        assert_eq!(serde_json::to_string(&line).unwrap(), new);
    }

    #[test]
    fn to_elrc_round_trip() {
        let mut line = LyricLine::simple(Some(59996), "Écho again".into());
        let word = |text: &str, start_ms, end_ms, bg| LyricWord {
            text: text.into(),
            start_ms,
            end_ms,
            bg,
        };
        line.words = Some(vec![
            word("Écho ", 60000, 60400, false),
            word("again", 60800, 61100, false),
            word("oh", 60100, 60600, true),
        ]);
        let lrc = to_elrc(&[line, LyricLine::simple(Some(63000), String::new())]);
        assert_eq!(lrc, "[01:00.00]<01:00.00>Écho <01:00.40><01:00.80>again<01:01.10>\n[01:00.10]<01:00.10>oh<01:00.60>\n[01:03.00]\n");
        let parsed = parse_elrc(&lrc);
        let words = parsed[0].words.as_ref().unwrap();
        assert_eq!((words[0].end_ms, words[1].start_ms, words[1].end_ms), (60400, 60800, 61100));
        assert_eq!(parsed[0].text, "Écho again");
        assert_eq!(parsed[1].text, "oh");
        assert!(parsed[2].text.is_empty());
    }

    #[test]
    fn to_elrc_puts_back_the_spaces_a_source_left_out() {
        let w = |t: &str, a, b| LyricWord { text: t.into(), start_ms: a, end_ms: b, bg: false };
        let mut bare = LyricLine::simple(Some(0), "Hello big world".into());
        bare.words = Some(vec![w("Hello", 0, 500), w("big", 500, 900), w("world", 900, 1400)]);
        let mut parts = LyricLine::simple(Some(2000), "dancing in".into());
        parts.words = Some(vec![w("danc", 2000, 2200), w("ing ", 2200, 2500), w("in", 2500, 2800)]);
        let mut comma = LyricLine::simple(Some(3000), "Hello, world!".into());
        comma.words = Some(vec![w("Hello", 3000, 3400), w("world", 3400, 3900)]);
        let lrc = to_elrc(&[bare, parts, comma]);
        let parsed = parse_elrc(&lrc);
        assert_eq!(parsed[0].text, "Hello big world", "{lrc}");
        assert_eq!(parsed[1].text, "dancing in", "the parts of a word stay together: {lrc}");
        assert_eq!(parsed[2].text, "Hello world", "a comma between them is still a break: {lrc}");
    }

    #[test]
    fn lrc_file_name_keeps_what_a_file_system_takes() {
        assert_eq!(lrc_file_name("Don't Stop Me Now", "Queen"), "Queen - Don't Stop Me Now.lrc");
        assert_eq!(lrc_file_name("नमस्ते दुनिया", "स्वर"), "स्वर - नमस्ते दुनिया.lrc");
        assert_eq!(lrc_file_name("T.N.T.", "AC/DC"), "AC DC - T.N.T..lrc");
        assert_eq!(lrc_file_name("a\nb?", ""), "a b.lrc");
        assert_eq!(lrc_file_name(" ", ""), "lyrics.lrc");
        assert_eq!(lrc_file_name("...Again", ""), "Again.lrc", "not a hidden file");
        assert_eq!(lrc_file_name("con", ""), "_con.lrc", "a device on Windows");
        assert_eq!(lrc_file_name("Con. Air", ""), "_Con. Air.lrc", "whatever follows its dot");
        assert_eq!(lrc_file_name("Con", "The Band"), "The Band - Con.lrc");
        let long = lrc_file_name(&"😀".repeat(100), "");
        assert!(long.len() <= 255 && long.trim_end_matches(".lrc").chars().all(|c| c == '😀'));
    }

    #[test]
    fn a_file_becomes_the_songs_lyrics_and_saves_as_it_shows() {
        let text = "\u{feff}[ti:Paper Boats]\r\n[offset:-500]\r\n\
            [00:01.00]<00:01.00>paper <00:01.50>boats<00:02.00>\r\n[00:03.00]down the gutter\r\n";
        let l = from_file("boats.lrc", text).unwrap();
        assert_eq!((l.provider.as_str(), l.source.as_str(), l.pinned), (FILE, "boats.lrc", true));
        assert_eq!(l.lines[0].text, "paper boats", "the mark ahead of the first row is no text");
        assert_eq!(l.lines[0].words.as_ref().unwrap().len(), 2);
        assert_eq!(l.offset_ms, 500, "a minus in the file is later, a plus here");
        let first = "\u{feff}[offset:-500]\n[00:01.00]paper boats\n[00:03.00]down the gutter";
        let first = from_file("boats.lrc", first).unwrap();
        assert_eq!(first.offset_ms, 500, "with the mark right ahead of it");

        let dir = std::env::temp_dir().join(format!("limusic-lrc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out.lrc");
        save_file(&l, &path).unwrap();
        let back = read_file(&path).unwrap();
        assert_eq!(
            back.lines.iter().map(|l| l.time_ms).collect::<Vec<_>>(),
            [Some(1500), Some(3500)]
        );
        assert_eq!(back.lines[0].words.as_ref().unwrap()[1].start_ms, 2000);
        assert_eq!(back.offset_ms, 0, "the nudge is in the times");
        // Earlier than the song's start stops at it.
        save_file(&Lyrics { offset_ms: -9000, ..l }, &path).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap().lines().last(),
            Some("[00:00.00]down the gutter")
        );

        std::fs::write(&path, b"[00:01.00]caf\xe9 lights\n").unwrap();
        assert_eq!(read_file(&path).unwrap_err(), "not_utf8");
        std::fs::write(&path, vec![b'a'; FILE_MAX_BYTES + 1]).unwrap();
        assert_eq!(read_file(&path).unwrap_err(), "too_large");
        assert_eq!(read_file(&dir).unwrap_err(), "unreadable");
        assert_eq!(read_file(&dir.join("gone.lrc")).unwrap_err(), "unreadable");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_broken_file_is_refused_with_its_reason() {
        let no = |text: &str| from_file("x.lrc", text).unwrap_err();
        for text in ["", "just words\nand more", "[ar:nobody]", "[00:00.00]all\n[00:00.00]at once"]
        {
            assert_eq!(no(text), "untimed", "{text}");
        }
        // Numbers that would overflow are no cues.
        assert_eq!(no("[18446744073709551615:00.00]far"), "untimed");
        assert_eq!(no("[00:18446744073709551615]far"), "untimed");
        let rows: String = (0..=FILE_MAX_LINES).map(|i| format!("[00:{i}]la\n")).collect();
        assert_eq!(no(&rows), "too_large");
        // Cues without end on one row: one line each, and never past the cap.
        let cues = format!("{}la", "[00:01]".repeat(100_000));
        assert_eq!(no(&cues), "too_large");
        assert_eq!(no(&format!("[00:01]a\n[00:02]{}", "la ".repeat(1000))), "too_large");
        let far = r#"[{"time": 1000, "text": "a"}, {"time": 9000000000, "text": "b"}]"#;
        assert_eq!(no(far), "unreadable");
    }

    #[test]
    fn parse_file_reads_lyric_files_and_leaves_plain_text_alone() {
        let elrc = parse_file("[00:10.00]<00:10.00>Hello <00:11.00>world<00:12.00>").unwrap();
        assert_eq!(elrc[0].words.as_ref().unwrap().len(), 2);
        let lrc = parse_file("[00:01.00]one\n[00:02.00]two").unwrap();
        assert_eq!(lrc.iter().map(|l| l.time_ms).collect::<Vec<_>>(), [Some(1000), Some(2000)]);
        assert!(parse_file("Just a line\nand another").unwrap().is_empty());
        assert_eq!(parse_file(&"a".repeat(FILE_MAX_BYTES + 1)).unwrap_err(), "too_large");
    }

    fn cached(provider: &str, words: bool) -> Lyrics {
        Lyrics {
            source: provider.into(),
            provider: provider.into(),
            synced: true,
            lines: vec![LyricLine {
                words: words.then(|| {
                    vec![LyricWord { text: "a".into(), start_ms: 5, end_ms: 9, bg: false }]
                }),
                ..LyricLine::simple(Some(0), "a".into())
            }],
            ..Default::default()
        }
    }

    #[test]
    fn a_cached_lyric_is_rechecked_when_it_is_old_enough_and_limusic_could_win() {
        const DAY: i64 = 24 * 3600;
        let order = provider_order(None);
        let due = |l: &Lyrics, age| recheck_due(l, age, &order, false);
        // Limusic's own: by revision, after a day.
        let ours = cached("limusic", true);
        assert_eq!(due(&ours, DAY - 1), None);
        assert_eq!(due(&ours, DAY + 1), Some(Recheck::Revision));
        // Anything else: after a week.
        let theirs = cached("lrclib", false);
        assert_eq!(due(&theirs, 6 * DAY), None);
        assert_eq!(due(&theirs, 7 * DAY + 1), Some(Recheck::Ask));
        // Another source pinned (picked by hand, or nudged) is never touched, whatever its age.
        let pinned = Lyrics { pinned: true, ..cached("lrclib", true) };
        assert_eq!(due(&pinned, 400 * DAY), None);
        // Limusic pinned still follows its revisions (#722).
        let pinned = Lyrics { pinned: true, ..ours.clone() };
        assert_eq!(due(&pinned, DAY - 1), None);
        assert_eq!(due(&pinned, DAY + 1), Some(Recheck::Revision));
        // The Limusic source switched off is the off switch for this too.
        let off = provider_order(Some("-limusic"));
        assert_eq!(recheck_due(&ours, 9 * DAY, &off, false), None);
        assert_eq!(recheck_due(&theirs, 9 * DAY, &off, false), None);
        // Below a source whose synced lyric a fresh walk would stop at, Limusic can't win.
        let below = provider_order(Some("lrclib,limusic"));
        assert_eq!(recheck_due(&theirs, 9 * DAY, &below, false), None);
        // Unless that lyric is one the walk would not have stopped at: line-synced with word
        // timing preferred, or plain.
        assert_eq!(recheck_due(&theirs, 9 * DAY, &below, true), Some(Recheck::Ask));
        let plain = Lyrics { synced: false, ..cached("lrclib", false) };
        assert_eq!(recheck_due(&plain, 9 * DAY, &below, false), Some(Recheck::Ask));
        // A row from before the provider was kept.
        assert_eq!(due(&cached("", false), 9 * DAY), Some(Recheck::Ask));
    }

    #[test]
    fn a_recheck_replaces_the_cache_only_for_a_newer_or_new_answer() {
        const NOW: i64 = 1_000_000;
        let path = std::env::temp_dir().join("limusic-lyrics-recheck-test.sqlite");
        std::fs::remove_file(&path).ok();
        let db = Db::open(&path).unwrap();
        let put = |id: &str, l: &Lyrics| {
            db.put_lyrics(id, Some(&serde_json::to_string(l).unwrap()), 5);
        };
        let row = |id: &str| {
            db.get_lyrics_row(id, NOW, MISS_TTL_SECS)
                .map(|(json, at)| (serde_json::from_str::<Lyrics>(&json.unwrap()).unwrap(), at))
        };
        let ours = Lyrics { revision: Some(3), ..cached("limusic", true) };
        let newer = || Lyrics {
            revision: Some(4),
            lines: vec![
                LyricLine::simple(Some(7), "b".into()),
                LyricLine::simple(Some(9), "c".into()),
            ],
            ..cached("Limusic", true)
        };

        // Unchanged (a 304), or no answer: the row stays as it is.
        put("same", &ours);
        assert!(!apply_recheck(&db, "same", Recheck::Revision, &ours, Ok(Fresh::Same), NOW));
        assert!(!apply_recheck(&db, "same", Recheck::Revision, &ours, Err("x".into()), NOW));
        assert_eq!(row("same").unwrap().0.revision, Some(3));

        // A newer revision replaces it, and the views are told.
        assert!(apply_recheck(&db, "same", Recheck::Revision, &ours, Ok(Fresh::New(newer())), NOW));
        let (l, at) = row("same").unwrap();
        assert_eq!(
            (l.revision, l.provider.as_str(), l.lines[0].text.as_str(), at),
            (Some(4), "limusic", "b", NOW)
        );

        // The same lines, credited to a new name: the footer is redrawn.
        let renamed = Lyrics { authors: vec!["carla".into()], ..row("same").unwrap().0 };
        let was = row("same").unwrap().0;
        assert!(apply_recheck(&db, "same", Recheck::Revision, &was, Ok(Fresh::New(renamed)), NOW));
        assert_eq!(row("same").unwrap().0.authors, ["carla"]);

        // The same lines under a revision the old row didn't know: kept, nothing to redraw.
        let unnumbered = Lyrics { revision: None, ..ours.clone() };
        put("old-row", &unnumbered);
        let again = Lyrics { source: "limusic".into(), ..ours.clone() };
        assert!(!apply_recheck(
            &db,
            "old-row",
            Recheck::Revision,
            &unnumbered,
            Ok(Fresh::New(again)),
            NOW
        ));
        assert_eq!(row("old-row").unwrap().0.revision, Some(3));

        // Taken down: forgotten, so the next look walks the list.
        put("gone", &ours);
        assert!(apply_recheck(&db, "gone", Recheck::Revision, &ours, Ok(Fresh::Gone), NOW));
        assert!(row("gone").is_none());

        // Another source's lyric: a miss leaves it, a hit replaces it, no answer asks again in a day.
        let theirs = cached("lrclib", false);
        put("other", &theirs);
        assert!(!apply_recheck(&db, "other", Recheck::Ask, &theirs, Ok(Fresh::Gone), NOW));
        assert_eq!(row("other").unwrap().0.provider, "lrclib");
        assert!(!apply_recheck(&db, "other", Recheck::Ask, &theirs, Err("offline".into()), NOW));
        assert_eq!(row("other").unwrap().1, NOW - RECHECK_OTHER_SECS + RECHECK_LIMUSIC_SECS);
        assert!(apply_recheck(&db, "other", Recheck::Ask, &theirs, Ok(Fresh::New(newer())), NOW));
        assert_eq!(row("other").unwrap().0.provider, "limusic");

        // Pinned or nudged while the request was away: the answer is dropped.
        put("pinned", &Lyrics { pinned: true, offset_ms: 120, ..ours.clone() });
        assert!(!apply_recheck(
            &db,
            "pinned",
            Recheck::Revision,
            &ours,
            Ok(Fresh::New(newer())),
            NOW
        ));
        assert!(!apply_recheck(&db, "pinned", Recheck::Revision, &ours, Ok(Fresh::Gone), NOW));
        let (l, _) = row("pinned").unwrap();
        assert_eq!((l.revision, l.offset_ms), (Some(3), 120));
        // Picked by hand, then edited on the service (#722): the new revision keeps the pin, and
        // drops the nudge only when the lines moved.
        let picked = Lyrics { pinned: true, offset_ms: 120, ..ours.clone() };
        put("picked", &picked);
        let renamed = Lyrics { authors: vec!["carla".into()], ..ours.clone() };
        assert!(apply_recheck(
            &db,
            "picked",
            Recheck::Revision,
            &picked,
            Ok(Fresh::New(renamed)),
            NOW
        ));
        let (l, _) = row("picked").unwrap();
        assert_eq!((l.pinned, l.offset_ms), (true, 120));
        assert!(apply_recheck(&db, "picked", Recheck::Revision, &l, Ok(Fresh::New(newer())), NOW));
        let (l, _) = row("picked").unwrap();
        assert_eq!((l.revision, l.pinned, l.offset_ms), (Some(4), true, 0));
        // Taken down: the pin goes with it, the next look walks the list.
        assert!(apply_recheck(&db, "picked", Recheck::Revision, &l, Ok(Fresh::Gone), NOW));
        assert!(row("picked").is_none());
        // Cleared meanwhile: nothing comes back.
        assert!(!apply_recheck(
            &db,
            "cleared",
            Recheck::Ask,
            &theirs,
            Ok(Fresh::New(newer())),
            NOW
        ));
        assert!(row("cleared").is_none());

        // The stamp moves without the lyric, and a "no lyrics" verdict keeps its own.
        db.put_lyrics("miss", None, 5);
        db.touch_lyrics("miss", 99);
        db.touch_lyrics("same", 99);
        assert_eq!(db.get_lyrics_row("miss", 6, MISS_TTL_SECS), Some((None, 5)));
        assert_eq!(row("same").unwrap().1, 99);
        std::fs::remove_file(&path).ok();
    }

    /// Against a local copy of the service, on a song of its own (the environment of
    /// `limusic::tests::local_service`).
    #[tokio::test]
    #[ignore = "needs a local lyrics server"]
    async fn local_service_recheck() {
        let admin = std::env::var("LIMUSIC_TEST_ADMIN").unwrap();
        let published = crate::limusic::publish_for_test(&admin, "DDDDDDDDDDD").await;
        let Fresh::New(l) = limusic_fetch("DDDDDDDDDDD", &[], None).await.unwrap() else {
            panic!("the song has a lyric");
        };
        let revision = l.revision.expect("the answer names its revision");
        assert_eq!(revision, published);
        assert_eq!(l.limusic_id.as_deref(), Some("DDDDDDDDDDD"));
        // Another upload of the song, which has no lyric of its own: found by name, and the
        // answer says where the lyric is filed. No length, no name: it could be any version.
        let name = |d: &str| {
            [
                ("title", "a test song".into()),
                ("artist", "A test artist".into()),
                ("duration", d.into()),
            ]
        };
        let Ok(Fresh::New(twin)) = limusic_fetch("TTTTTTTTTTT", &name("201"), None).await else {
            panic!("another upload of the song has its lyric");
        };
        assert_eq!(
            (twin.limusic_id.as_deref(), twin.revision),
            (Some("DDDDDDDDDDD"), Some(revision))
        );
        assert!(matches!(limusic_fetch("TTTTTTTTTTT", &name("205"), None).await, Ok(Fresh::Gone)));
        assert!(matches!(limusic_fetch("TTTTTTTTTTT", &[], None).await, Ok(Fresh::Gone)));
        assert!(matches!(limusic_fetch("DDDDDDDDDDD", &[], Some(revision)).await, Ok(Fresh::Same)));
        assert!(matches!(
            limusic_fetch("DDDDDDDDDDD", &[], Some(revision - 1)).await,
            Ok(Fresh::New(_))
        ));
        assert!(matches!(limusic_fetch("ZZZZZZZZZZZ", &[], None).await, Ok(Fresh::Gone)));
        assert!(matches!(limusic_fetch("ZZZZZZZZZZZ", &[], Some(1)).await, Ok(Fresh::Gone)));
    }

    #[test]
    fn limusic_holds_no_source_back() {
        let slots = |s| start_slots(provider_order(s));
        assert_eq!(slots(None)[..3], [("limusic", 0), ("unison", 0), ("lyricsplus", 1)]);
        // Lower down it shares the slot of the source after it; switched off it isn't asked.
        assert_eq!(
            slots(Some("unison,limusic,lyricsplus"))[..3],
            [("unison", 0), ("limusic", 1), ("lyricsplus", 1)]
        );
        assert_eq!(
            slots(Some("-limusic,unison,lyricsplus"))[..2],
            [("unison", 0), ("lyricsplus", 1)]
        );
    }

    #[test]
    fn hints_go_out_for_mirrored_word_timed_lyrics_only() {
        let lyrics = |provider: &str, words: bool| Lyrics {
            provider: provider.into(),
            synced: true,
            lines: vec![LyricLine {
                words: words.then(|| {
                    vec![LyricWord { text: "a".into(), start_ms: 0, end_ms: 9, bg: false }]
                }),
                ..LyricLine::simple(Some(0), "a".into())
            }],
            ..Default::default()
        };
        let req = |video_id: &str, searched| LyricsRequest {
            video_id: video_id.into(),
            title: "t".into(),
            artists: "a".into(),
            album: None,
            duration: None,
            searched,
        };
        let plain = req("FkxEE7wZ83c", false);
        for p in ["unison", "lyricsplus"] {
            assert!(hint_due(&lyrics(p, true), true, &plain), "{p}");
        }
        assert!(!hint_due(&lyrics("lrcred", true), true, &plain), "its terms want a link back");
        assert!(!hint_due(&lyrics("lrclib", true), true, &plain));
        assert!(!hint_due(&lyrics("limusic", true), true, &plain), "its own answer");
        assert!(!hint_due(&lyrics("unison", false), true, &plain), "no words");
        assert!(!hint_due(&lyrics("unison", true), false, &plain), "Limusic switched off");
        assert!(!hint_due(&lyrics("unison", true), true, &req("FkxEE7wZ83c", true)), "search");
        let local = req(&format!("{}/music/a.flac", crate::local::SONG_PREFIX), false);
        assert!(!hint_due(&lyrics("unison", true), true, &local), "local file");
    }

    #[test]
    fn word_timed_lyrics_settle_the_walk_when_preferred() {
        let line = |words: bool| LyricLine {
            words: words
                .then(|| vec![LyricWord { text: "a".into(), start_ms: 0, end_ms: 9, bg: false }]),
            ..LyricLine::simple(Some(0), "a".into())
        };
        let lyrics =
            |synced, words| Lyrics { synced, lines: vec![line(words)], ..Default::default() };
        let (plain, lines, words) = (lyrics(false, false), lyrics(true, false), lyrics(true, true));
        assert!(!settles(&plain, false) && !settles(&plain, true));
        assert!(settles(&lines, false), "line-synced still wins with the setting off");
        assert!(!settles(&lines, true), "held while a source below may have words");
        assert!(settles(&words, false) && settles(&words, true));
        let instrumental = Lyrics { instrumental: true, ..Default::default() };
        assert!(settles(&instrumental, true));
    }

    /// Unison's answer, trimmed from "Love Never Felt So Good" (FkxEE7wZ83c, 2026-11-02): the
    /// composer's TTML, word-timed. LRC and plain arrive in the same envelope.
    #[test]
    fn unison_reads_each_format() {
        let json = r#"{"success":true,"data":{"id":1494,"videoId":"FkxEE7wZ83c","format":"ttml","syncType":"richsync","lyrics":"<tt xmlns=\"http://www.w3.org/ns/ttml\" xmlns:ttm=\"http://www.w3.org/ns/ttml#metadata\" xml:lang=\"en\"><body dur=\"4:06.040\"><div><p begin=\"0:16.929\" end=\"0:21.439\" ttm:agent=\"v1\"><span begin=\"0:16.929\" end=\"0:17.855\">Baby,</span> <span begin=\"0:18.944\" end=\"0:19.448\">love</span></p><p begin=\"0:22.502\" end=\"0:25.291\" ttm:agent=\"v1\"><span begin=\"0:22.502\" end=\"0:22.773\">And</span></p></div></body></tt>"}}"#;
        let u = serde_json::from_str::<UnisonAnswer>(json).unwrap().data;
        let l = unison_to_lyrics(u).unwrap();
        assert!(l.synced);
        assert_eq!(l.source, "Unison");
        assert_eq!(l.lines.len(), 2);
        assert_eq!(l.lines[0].time_ms, Some(16929));
        let w = &l.lines[0].words.as_ref().unwrap()[1];
        assert_eq!((w.start_ms, w.end_ms), (18944, 19448));

        let lrc =
            UnisonLyrics { format: "lrc".into(), lyrics: "[00:01.00]One\n[00:02.50]Two".into() };
        let l = unison_to_lyrics(lrc).unwrap();
        assert!(l.synced);
        assert_eq!(l.lines[1].time_ms, Some(2500));

        let plain = UnisonLyrics { format: "plain".into(), lyrics: "One\n\nTwo\n".into() };
        let l = unison_to_lyrics(plain).unwrap();
        assert!(!l.synced);
        assert_eq!(l.lines.len(), 3);

        assert!(unison_to_lyrics(UnisonLyrics { format: "ttml".into(), lyrics: String::new() })
            .is_none());
    }

    /// LyricsPlus' shape, trimmed from "Spring Day": word-timed, with Apple's reading.
    #[test]
    fn kpoe_keeps_words_and_readings_and_drops_other_songs() {
        let json = r#"{"type":"Word","metadata":{"totalDuration":"4:34.000"},"lyrics":[
            {"time":21682,"duration":1297,"text":"보고 싶다","syllabus":[{"time":21682,"duration":241,"text":"보"},{"time":21923,"duration":183,"text":"고 "}],
             "transliteration":{"text":"bogo sipda","syllabus":[{"time":21682,"duration":424,"text":"bogo "}]}},
            {"time":30000,"duration":1000,"text":"Hey","syllabus":[],"transliteration":{"text":"Hey","syllabus":[]}}]}"#;
        let k = || serde_json::from_str::<Kpoe>(json).unwrap();
        let l = kpoe_to_lyrics(k(), Some(274.0)).unwrap();
        assert!(l.synced);
        assert_eq!(l.source, "LyricsPlus");
        let first = &l.lines[0];
        assert_eq!((first.time_ms, first.end_time_ms), (Some(21682), Some(22979)));
        let w = &first.words.as_ref().unwrap()[1];
        assert_eq!((w.text.as_str(), w.start_ms, w.end_ms), ("고 ", 21923, 22106));
        assert_eq!(first.romanized.as_deref(), Some("bogo sipda"));
        assert!(first.romanized_words.is_some());
        // A Latin line repeated as its own reading is no reading.
        assert_eq!(l.lines[1].romanized, None);
        // Its search strays onto other songs off the same album: the length has to agree.
        assert!(kpoe_to_lyrics(k(), Some(188.0)).is_none());
        assert!(kpoe_to_lyrics(k(), None).is_some());
    }

    /// #539, trimmed from LyricsPlus' "Birds Eye View" (Alina Baraz): Apple's untimed lyrics with
    /// every line at 0, labelled "Word" with no syllables.
    #[test]
    fn lyrics_on_one_cue_are_plain() {
        let json = r#"{"type":"Word","metadata":{"source":"qApple","totalDuration":""},"lyrics":[
            {"time":0,"duration":0,"text":"Show me how good it can get","syllabus":[]},
            {"time":0,"duration":0,"text":"Life isn't over quite yet","syllabus":[]}]}"#;
        let l = kpoe_to_lyrics(serde_json::from_str(json).unwrap(), Some(171.0)).unwrap();
        assert!(l.synced, "what the providers hand over");
        let l = unsync_flat(l);
        assert!(!l.synced);
        assert!(l.lines.iter().all(|l| l.time_ms.is_none() && l.end_time_ms.is_none()));
        assert_eq!(l.lines[1].text, "Life isn't over quite yet");

        // Same from an LRC, which LRCLIB declares synced without asking the lines.
        let lrc = "[00:00.00]one\n[00:00.00]two";
        let l = Lyrics { synced: true, lines: parse_lrc(lrc), ..Default::default() };
        assert!(!unsync_flat(l).synced);

        // One line on one cue, but its words are timed: the sweep stays.
        let l = Lyrics {
            synced: true,
            lines: parse_elrc("[00:01.00]<00:01.00>a <00:02.00>b"),
            ..Default::default()
        };
        assert!(unsync_flat(l).synced);

        // Real cues, credit lines at 0 included, stay synced.
        let lrc = "[00:00.00]credits\n[00:00.00]more credits\n[00:09.02]one";
        let l = Lyrics { synced: true, lines: parse_lrc(lrc), ..Default::default() };
        let l = unsync_flat(l);
        assert!(l.synced);
        assert_eq!(l.lines[2].time_ms, Some(9020));
    }

    #[test]
    fn search_title_drops_asides_and_suffixes() {
        assert_eq!(
            search_title(
                "Bad Apple／ Lizz Robinett (English Cover) | Lyrics/Lyric Video [English]"
            ),
            "Bad Apple／ Lizz Robinett"
        );
        assert_eq!(search_title("【MV】 我的驕傲 （Official Video）"), "我的驕傲");
        assert_eq!(search_title("Shape of You"), "Shape of You");
        assert_eq!(search_title("(Intro)"), "");
    }

    #[test]
    fn lrc_mux_combines_lines_and_word_sources() {
        let primary = vec![LyricLine::simple(Some(10000), "Hello world".into())];
        let word_source = vec![LyricLine {
            time_ms: Some(10100),
            end_time_ms: Some(14000),
            text: "Hello world".into(),
            words: Some(vec![LyricWord {
                text: "Hello ".into(),
                start_ms: 10100,
                end_ms: 12000,
                bg: false,
            }]),
            translation: Some("Halo dunia".into()),
            ..Default::default()
        }];
        let muxed = lrc_mux(primary, word_source);
        assert_eq!(muxed.len(), 1);
        assert!(muxed[0].words.is_some());
        assert_eq!(muxed[0].translation.as_deref(), Some("Halo dunia"));
    }

    /// Are the external providers still alive? Hits them all for real, so it is NOT in the default
    /// run (network tests are opt-in, or `cargo test` fails offline):
    ///   cargo test -p limusic-core --lib -- --ignored --nocapture
    ///
    /// This exists because a provider that is *broken* and a provider that simply *has no lyrics
    /// for this track* both return `Ok(None)`, and nothing else in the chain can tell them apart:
    /// each one just falls through to the next. Netease and Kugou both shipped in PR #13 querying
    /// endpoints that answered an error for every track, and stayed unnoticed for exactly that
    /// reason. Run this after touching a provider, and whenever lyrics quietly get worse.
    ///
    /// **Read the output, don't just trust the pass.** It fails only when *every* provider is
    /// silent, because a single "no hit" is not proof of breakage: these are third-party
    /// catalogues, they drop tracks, and Kugou in particular throttles by IP and answers
    /// `total: 0` to everything for a while rather than returning an error. A provider that is
    /// genuinely dead prints "no hit" on every track you try, run after run.
    #[tokio::test]
    #[ignore = "hits the live lyrics APIs"]
    async fn providers_are_alive() {
        let req = LyricsRequest {
            video_id: "test".into(),
            title: "Shape of You".into(),
            artists: "Ed Sheeran".into(),
            album: None,
            duration: Some(233.0),
            searched: false,
        };
        let mut alive = 0;
        for (name, hit) in [
            ("LyricsPlus", lyricsplus_get(&req).await),
            ("Lrc.Red", lrcred_get(&req).await),
            ("Netease Cloud Music", netease_get(&req).await),
            ("QQ Music", qqmusic_get(&req).await),
            ("Kugou", kugou_get(&req).await),
        ] {
            match hit {
                Ok(Some(l)) => {
                    let words = l.lines.iter().any(|l| l.words.is_some());
                    println!("{name}: {} lines, synced={}, words={words}", l.lines.len(), l.synced);
                    assert_eq!(l.source, name);
                    assert!(!l.lines.is_empty());
                    alive += 1;
                }
                Ok(None) => println!("{name}: NO HIT"),
                Err(e) => println!("{name}: ERROR {e}"),
            }
        }
        assert!(alive > 0, "no lyrics from any provider (offline?)");

        // Lrc.Red's word timings come in its own LRC dialect, and the karaoke sweep renders
        // nothing without them. Checked here rather than in its own test: a second live test runs
        // concurrently with this one, and the added latency alone was enough to trip another
        // provider's 8s timeout and fail the run.
        let lrcred = lrcred_get(&req).await.unwrap().expect("Lrc.Red hit");
        assert!(lrcred.lines.iter().any(|l| l.words.is_some()));

        // #329: neither title matches an LRCLIB track name, so only the free-text retries find
        // them. The second is what YouTube Music actually sends for a fan lyric video.
        for (title, artists) in [
            ("Bad Apple!! (Lizz Robinett English Cover)", "Lizz Robinett"),
            (
                "Bad Apple／ Lizz Robinett (English Cover) | Lyrics/Lyric Video [English]",
                "Lyrics Radio",
            ),
        ] {
            let cover = LyricsRequest {
                video_id: "test".into(),
                title: title.into(),
                artists: artists.into(),
                album: None,
                duration: Some(283.0),
                searched: false,
            };
            let hit = lrclib_search(&cover).await.unwrap().expect("LRCLIB free-text hit");
            assert!(hit.has_synced(), "{title}");
        }
    }
}
