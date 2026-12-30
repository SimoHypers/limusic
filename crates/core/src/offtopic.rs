//! The parts of a music video that are not music (the talk before the song, a scene in the middle,
//! the credits), skipped where SponsorBlock's listeners marked them. Off until switched on.
//!
//! Only its `music_offtopic` category, and only read: no votes, no submissions. It is asked by hash
//! prefix, so it learns five characters many videos share and never which one plays. The data is
//! CC BY-NC-SA 4.0, credited in the setting's text (D209).
//!
//! What is here decides; `AppState::skip_offtopic` moves the player.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use innertube::SongItem;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::db::Db;
use crate::state::AppState;

/// The switch in Settings, Playback.
pub const KEY: &str = "skip_offtopic";
const API: &str = "https://sponsor.ajay.app/api/skipSegments";
const CATEGORY: &str = "music_offtopic";
/// Past this the video plays as it is: a jump this late is worse than the talk.
const TIMEOUT: Duration = Duration::from_secs(3);

/// The least worth a jump, in seconds. Two parts with less between them are one.
const LEAST: f64 = 1.0;
/// A part that runs to the end is left this long before it, so that the track ends by itself and
/// everything that hangs on its end (the next track, repeat one, the sleep timer) goes its own way.
const TAIL: f64 = 0.5;
/// Less music than this in a video means the marks are not to be trusted.
const LEAST_MUSIC: f64 = 30.0;
/// How far the video's length may be from the one a part was marked on. Further, it was cut since.
const SAME_CUT: f64 = 2.0;

/// Seconds into the video, whatever the speed it plays at.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Part {
    start: f64,
    end: f64,
    /// The video's length when this was marked, 0 when not known.
    of: f64,
}

impl Part {
    fn holds(&self, pos: f64) -> bool {
        (self.start..self.end).contains(&pos)
    }
}

/// The parts of the track being heard, and the answers of this run.
#[derive(Default)]
pub struct Skips {
    /// By video, those without any too. `None` while its request is out.
    known: HashMap<String, Option<Arc<[Part]>>>,
    /// The music video being heard. Empty for anything else, and while the switch is off.
    id: String,
    parts: Arc<[Part]>,
    /// The previous position tick.
    last: Option<f64>,
    /// Where the listener went by hand and what was skipped, this play. A part one of these is in
    /// is not skipped (again).
    settled: Vec<f64>,
    /// Seconds jumped over this play.
    skipped: f64,
}

impl Skips {
    /// A play starts from its beginning, of the same track or of another.
    pub fn new_play(&mut self) {
        self.last = None;
        self.settled.clear();
        self.skipped = 0.;
    }

    /// `id` is what is heard from here on, `None` when it is nothing to ask about. The same one
    /// again (reloaded where it was) changes nothing.
    fn hears(&mut self, id: Option<&str>) {
        let id = id.unwrap_or("");
        if self.id != id {
            self.new_play();
            self.id = id.to_owned();
            self.parts = self.known.get(id).cloned().flatten().unwrap_or_default();
        }
    }

    /// The answer about `id`, `None` for a request that failed: its next play may ask again.
    fn answered(&mut self, id: String, parts: Option<Vec<Part>>) {
        let Some(parts) = parts else {
            self.known.remove(&id);
            return;
        };
        let parts: Arc<[Part]> = parts.into();
        if self.id == id {
            self.parts = parts.clone();
        }
        self.known.insert(id, Some(parts));
    }

    /// The listener went to `pos` by hand: a part they land in is played.
    pub fn went_to(&mut self, pos: f64) {
        if !self.id.is_empty() {
            self.settled.push(pos);
        }
    }

    /// The part to skip at `pos`, if any.
    fn at(&self, pos: f64) -> Option<Part> {
        let part = self.parts.iter().find(|p| p.holds(pos))?;
        (!self.settled.iter().any(|s| part.holds(*s))).then_some(*part)
    }

    /// Whether playback, now at `pos`, is in a part to skip. Only a tick that carries on from the
    /// one before it counts: a lone one can be the track before's, or the next one's come early.
    pub fn due(&mut self, pos: f64) -> bool {
        let last = self.last.replace(pos);
        last.is_some_and(|l| (l..l + 2.).contains(&pos)) && self.at(pos).is_some()
    }

    /// Where to go from `pos` in `id`, `secs` long. That part is settled with this, whatever the
    /// answer is.
    pub fn skip(&mut self, id: &str, pos: f64, secs: f64) -> Option<f64> {
        let part = self.at(pos).filter(|_| self.id == id)?;
        self.settled.push(pos);
        let talk = |p: &Part| (p.end.min(secs) - p.start).max(0.);
        let music = secs - self.parts.iter().map(talk).sum::<f64>();
        let same_cut = part.of <= 0. || (part.of - secs).abs() <= SAME_CUT;
        let to = part.end.min(secs - TAIL);
        if !same_cut || music < LEAST_MUSIC || to - pos < LEAST {
            return None;
        }
        self.skipped += to - pos;
        Some(to)
    }

    /// Seconds of this play that were jumped over, so not heard.
    pub fn skipped(&self) -> f64 {
        self.skipped
    }
}

fn enabled(db: &Db) -> bool {
    db.get_setting(KEY).as_deref() == Some("true")
}

/// A music video by YouTube's own word (`musicVideoType`, which `/player` settles on the row before
/// it plays), and not an episode, an upload or a file. Not whether its picture shows: the talk is
/// in the sound.
fn is_music_video(item: &SongItem) -> bool {
    item.is_video
        && !item.is_episode
        && !item.is_upload
        && !crate::local::is_local_song(&item.video_id)
}

/// Ask about `item`, playing or up next, unless it was asked about in this run. Never waited for.
/// Nothing is sent in a private session (D202), which goes by what is known. False for a track with
/// nothing to ask.
pub fn ask(state: &AppState, item: &SongItem, live: bool) -> bool {
    if live || !is_music_video(item) || !enabled(&state.db) {
        return false;
    }
    let private = state.db.private_session();
    let mut skips = state.offtopic.lock().unwrap();
    if private || skips.known.contains_key(&item.video_id) {
        return true;
    }
    if let Some(st) = state.app.try_state() {
        let id = item.video_id.clone();
        skips.known.insert(id.clone(), None);
        crate::rt::spawn(async move {
            // A guest never skips by itself, so there is nothing to ask for. The private session can
            // have been turned on since.
            let quiet = st.lt.is_guest().await || st.db.private_session();
            let parts = if quiet { None } else { fetch(&id).await };
            st.offtopic.lock().unwrap().answered(id, parts);
        });
    }
    true
}

/// `item` is what is heard from here on.
pub fn playing(state: &AppState, item: &SongItem, live: bool) {
    let asked = ask(state, item, live);
    state.offtopic.lock().unwrap().hears(asked.then_some(item.video_id.as_str()));
}

/// One request. `None` when there was no answer, an empty list when nothing is marked.
async fn fetch(id: &str) -> Option<Vec<Part>> {
    let get = async {
        let res = crate::http::client()
            .get(format!("{API}/{}", prefix(id)))
            .query(&[("category", CATEGORY), ("actionType", "skip")])
            .header(reqwest::header::USER_AGENT, concat!("Limusic/", env!("CARGO_PKG_VERSION")))
            .timeout(TIMEOUT)
            .send()
            .await?;
        // Its way to say that no video under this prefix has any.
        if res.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(String::from("[]"));
        }
        res.error_for_status()?.text().await
    };
    let got = get.await.map_err(|e| e.without_url().to_string());
    match got.and_then(|body| parse(&body, id).map_err(|e| e.to_string())) {
        Ok(parts) => Some(parts),
        Err(e) => {
            tracing::debug!("no answer about the parts that are not music: {e}");
            None
        }
    }
}

/// What is sent of a video's id: the first five characters of its SHA-256, as the service advises.
fn prefix(id: &str) -> String {
    format!("{:x}", Sha256::digest(id))[..5].to_owned()
}

#[derive(Deserialize)]
struct Video {
    #[serde(rename = "videoID")]
    id: String,
    segments: Vec<Segment>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Segment {
    segment: [f64; 2],
    category: String,
    action_type: String,
    #[serde(default)]
    video_duration: f64,
}

/// The parts of `id` in an answer, which holds every video under the same prefix. In order, and
/// those that touch or overlap as one, if they were marked on the same cut.
fn parse(body: &str, id: &str) -> serde_json::Result<Vec<Part>> {
    let videos: Vec<Video> = serde_json::from_str(body)?;
    let mut all: Vec<Part> = videos
        .into_iter()
        .filter(|v| v.id == id)
        .flat_map(|v| v.segments)
        .filter(|s| s.category == CATEGORY && s.action_type == "skip")
        .map(|s| Part { start: s.segment[0].max(0.), end: s.segment[1], of: s.video_duration })
        .filter(|p| p.end > p.start)
        .collect();
    all.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut parts: Vec<Part> = Vec::new();
    for p in all {
        match parts.last_mut() {
            Some(last) if p.start < last.end + LEAST && (p.of - last.of).abs() <= SAME_CUT => {
                last.end = last.end.max(p.end)
            }
            _ => parts.push(p),
        }
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real answer (30 December 2026), its ids shortened. SponsorBlock data, CC BY-NC-SA 4.0,
    /// https://sponsor.ajay.app. Two videos share the prefix.
    const ANSWER: &str = include_str!("../tests/fixtures/sponsorblock/two_videos.json");
    const VIDEO: &str = "sOnqjkJTMaA";

    fn part(start: f64, end: f64) -> Part {
        Part { start, end, of: 0. }
    }

    /// `v` starts playing, with `parts` known.
    fn heard(parts: &[Part]) -> Skips {
        let mut s = Skips::default();
        s.hears(Some("v"));
        s.answered("v".into(), Some(parts.to_vec()));
        s
    }

    /// Play from `from` to `to` in a track of `secs`, four ticks a second, as `on_position` does.
    /// Every jump made, as (from, to), and where playback is then.
    fn play(s: &mut Skips, from: f64, to: f64, secs: f64) -> Vec<(f64, f64)> {
        let (mut pos, mut jumps) = (from, Vec::new());
        while pos < to {
            if s.due(pos) {
                if let Some(at) = s.skip("v", pos, secs) {
                    jumps.push((pos, at));
                    pos = at;
                    continue;
                }
            }
            pos += 0.25;
        }
        jumps
    }

    #[test]
    fn only_a_short_prefix_of_the_hash_is_sent() {
        assert_eq!(prefix(VIDEO), "6db9a");
    }

    #[test]
    fn an_answer_is_read_for_our_video_alone() {
        let parts = parse(ANSWER, VIDEO).unwrap();
        let of = 821.901;
        assert_eq!(
            parts,
            [
                Part { start: 0., end: 253.179, of },
                Part { start: 481.784, end: 508.178, of },
                Part { start: 650.331, end: 726.469, of },
            ]
        );
        assert_eq!(parse(ANSWER, "another").unwrap(), []);
        assert_eq!(parse("[]", VIDEO).unwrap(), []);
        assert!(parse("<html>", VIDEO).is_err());
    }

    #[test]
    fn other_kinds_are_dropped_and_overlaps_are_one() {
        let seg = |a: f64, b: f64, cat: &str, act: &str| {
            format!(r#"{{"segment":[{a},{b}],"category":"{cat}","actionType":"{act}"}}"#)
        };
        let list = [
            seg(50., 60., CATEGORY, "skip"),
            seg(0., 8., CATEGORY, "skip"),
            seg(8.5, 12., CATEGORY, "skip"),
            seg(55., 58., CATEGORY, "skip"),
            seg(20., 30., "sponsor", "skip"),
            seg(31., 40., CATEGORY, "mute"),
            seg(0., 0., CATEGORY, "full"),
            seg(45., 44., CATEGORY, "skip"),
        ]
        .join(",");
        let body = format!(r#"[{{"videoID":"v","segments":[{list}]}}]"#);
        assert_eq!(parse(&body, "v").unwrap(), [part(0., 12.), part(50., 60.)]);
    }

    #[test]
    fn a_part_is_skipped_once_wherever_it_is() {
        let mut s = heard(&[part(0., 12.), part(100., 130.), part(200., 239.8)]);
        // The first tick alone says nothing yet; the end part leaves the track its own end.
        let jumps = play(&mut s, 0., 239.9, 240.);
        assert_eq!(jumps, [(0.25, 12.), (100., 130.), (200., 239.5)]);
        // Back in front of one by hand: once is once.
        s.went_to(95.);
        assert_eq!(play(&mut s, 95., 140., 240.), []);
    }

    #[test]
    fn going_into_a_part_by_hand_plays_it() {
        let mut s = heard(&[part(0., 12.), part(100., 130.)]);
        s.went_to(110.);
        assert_eq!(play(&mut s, 110., 140., 240.), []);
        // Previous rewinds to 0, and the intro it lands in plays too: a second press goes back.
        s.went_to(0.);
        assert_eq!(play(&mut s, 0., 20., 240.), []);
        // Also when the answer comes after.
        let mut s = Skips::default();
        s.hears(Some("v"));
        s.went_to(105.);
        s.answered("v".into(), Some(vec![part(100., 130.)]));
        assert_eq!(play(&mut s, 105., 140., 240.), []);
    }

    #[test]
    fn a_late_answer_skips_what_is_left_and_a_failed_one_nothing() {
        let mut s = Skips::default();
        s.hears(Some("v"));
        assert_eq!(play(&mut s, 0., 3., 240.), []);
        s.answered("v".into(), Some(vec![part(0., 12.)]));
        assert_eq!(play(&mut s, 3., 20., 240.), [(3., 12.)]);

        let mut s = Skips::default();
        s.known.insert("v".into(), None);
        s.hears(Some("v"));
        s.answered("v".into(), None);
        assert_eq!(play(&mut s, 0., 240., 240.), []);
        assert!(!s.known.contains_key("v"), "its next play asks again");
    }

    #[test]
    fn every_play_skips_again_and_a_reload_does_not() {
        let mut s = heard(&[part(0., 12.)]);
        assert_eq!(play(&mut s, 0., 20., 240.).len(), 1);
        assert_eq!(s.skipped(), 11.75);
        // Reloaded where it was (a dead stream): the same play.
        s.hears(Some("v"));
        assert_eq!(play(&mut s, 5., 20., 240.), []);
        // Repeat one started it over.
        s.new_play();
        assert_eq!(s.skipped(), 0.);
        assert_eq!(play(&mut s, 0., 20., 240.).len(), 1);
        // Another track, then this one from what is known.
        s.hears(None);
        assert_eq!(play(&mut s, 0., 20., 240.), []);
        s.hears(Some("v"));
        assert_eq!(play(&mut s, 0., 20., 240.).len(), 1);
    }

    #[test]
    fn a_tick_of_another_track_skips_nothing() {
        let mut s = heard(&[part(0., 12.), part(200., 230.)]);
        // The last tick of the track before, then this one's first.
        assert!(!s.due(210.));
        assert!(!s.due(0.));
        assert!(s.due(0.1));
        // The queue is on another track already.
        assert_eq!(s.skip("w", 0.1, 240.), None);
        assert_eq!(s.skip("v", 0.1, 240.), Some(12.));
    }

    #[test]
    fn marks_that_do_not_fit_the_video_are_left_alone() {
        // Marked on a longer cut.
        let mut s = heard(&[Part { start: 0., end: 12., of: 250. }]);
        assert_eq!(play(&mut s, 0., 20., 240.), []);
        // One of them on a longer cut: it lends its end to none it overlaps.
        let body = r#"[{"videoID":"v","segments":[
            {"segment":[0,10],"category":"music_offtopic","actionType":"skip","videoDuration":240},
            {"segment":[8,50],"category":"music_offtopic","actionType":"skip","videoDuration":300}]}]"#;
        let mut s = heard(&parse(body, "v").unwrap());
        assert_eq!(play(&mut s, 0., 60., 240.), [(0.25, 10.)]);
        // One past the end of this cut is no music to count on.
        let mut s = heard(&[part(0., 220.), Part { start: 500., end: 600., of: 600. }]);
        assert_eq!(play(&mut s, 0., 240., 240.), []);
        // Next to no music left: repeat one would spin.
        let mut s = heard(&[part(0., 238.)]);
        assert_eq!(play(&mut s, 0., 240., 240.), []);
        // Hardly anything left of it.
        let mut s = heard(&[part(0., 0.9)]);
        assert_eq!(play(&mut s, 0., 5., 240.), []);
    }

    #[test]
    fn only_a_music_video_is_asked_about() {
        let video = SongItem { video_id: "v".into(), is_video: true, ..SongItem::default() };
        assert!(is_music_video(&video));
        assert!(!is_music_video(&SongItem { is_video: false, ..video.clone() }));
        assert!(!is_music_video(&SongItem { is_episode: true, ..video.clone() }));
        assert!(!is_music_video(&SongItem { is_upload: true, ..video.clone() }));
        let file = SongItem { video_id: format!("{}x", crate::local::SONG_PREFIX), ..video };
        assert!(!is_music_video(&file));
    }
}
