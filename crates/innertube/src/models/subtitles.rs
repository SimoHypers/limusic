//! A video's subtitles: the tracks its `/player` reply lists, and the lines of one of them.

use serde::{Deserialize, Serialize};
use serde_json::Value;

const HOST: &str = "https://www.youtube.com";

/// What `/player` says of a video's subtitles. Only tracks somebody wrote: what speech recognition
/// makes of a song is no lyric, but it names the language that is sung.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subtitles {
    pub sung: Option<String>,
    pub tracks: Vec<SubtitleTrack>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleTrack {
    pub lang: String,
    /// Signed for this connection, and good for about as long as the reply's stream URLs.
    pub url: String,
}

/// What is on screen at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub rows: Vec<String>,
}

impl Subtitles {
    /// From the reply's `captions`. `None` when nobody wrote any.
    pub(crate) fn of(captions: &Value) -> Option<Self> {
        let list =
            captions.pointer("/playerCaptionsTracklistRenderer/captionTracks")?.as_array()?;
        let mut out = Subtitles::default();
        for t in list {
            let text = |k: &str| t.get(k).and_then(Value::as_str);
            let Some(lang) = text("languageCode") else { continue };
            if text("kind") == Some("asr") {
                out.sung.get_or_insert_with(|| lang.to_owned());
            } else if let Some(url) = text("baseUrl").and_then(track_url) {
                out.tracks.push(SubtitleTrack { lang: lang.to_owned(), url });
            }
        }
        (!out.tracks.is_empty()).then_some(out)
    }

    /// The track in `lang`: the very code first, else the same language and script.
    pub fn track(&self, lang: &str) -> Option<&SubtitleTrack> {
        let exact = self.tracks.iter().find(|t| t.lang.eq_ignore_ascii_case(lang));
        exact.or_else(|| self.tracks.iter().find(|t| written_in(&t.lang) == written_in(lang)))
    }

    /// Whether the song is sung in `lang`, as far as speech recognition could tell.
    pub fn sung_in(&self, lang: &str) -> bool {
        self.sung.as_deref().is_some_and(|s| written_in(s) == written_in(lang))
    }
}

/// A track's address on YouTube, `None` for one it would not answer. `exp=xpe` and `xpv` mark the
/// ones that want a PoToken of their own (as yt-dlp reads them), and come back empty without it.
fn track_url(base: &str) -> Option<String> {
    let url = if base.starts_with('/') { format!("{HOST}{base}") } else { base.to_owned() };
    let parsed = reqwest::Url::parse(&url).ok()?;
    let ours = url.starts_with(&format!("{HOST}/api/timedtext?"));
    let wants_token = parsed
        .query_pairs()
        .any(|(k, v)| k == "exp" && v.split(',').any(|e| matches!(e, "xpe" | "xpv")));
    (ours && !wants_token).then_some(url)
}

/// A language code as language and script, which is what decides whether somebody can read it:
/// `pt-BR` is `pt`, `zh-TW` is `zh-Hant`, and romaji (`ja-Latn`) is not `ja`.
fn written_in(code: &str) -> (String, Option<String>) {
    let code = code.to_ascii_lowercase().replace('_', "-");
    let mut parts = code.split('-');
    let lang = match parts.next().unwrap_or_default() {
        "iw" => "he",
        "in" => "id",
        "nb" | "nn" => "no",
        "tl" => "fil",
        other => other,
    };
    let rest: Vec<&str> = parts.collect();
    let script = rest.iter().find(|p| p.len() == 4 && p.bytes().all(|b| b.is_ascii_alphabetic()));
    let script = script.copied().or_else(|| match lang {
        "zh" if rest.iter().any(|p| matches!(*p, "tw" | "hk" | "mo")) => Some("hant"),
        "zh" => Some("hans"),
        _ => None,
    });
    (lang.to_owned(), script.map(str::to_owned))
}

/// A track asked for as `fmt=json3`, in order. Rows with no words in them ("♪", "[Music]") are left out.
pub(crate) fn parse_cues(json3: &str) -> Vec<Cue> {
    let v: Value = serde_json::from_str(json3).unwrap_or_default();
    let ms = |e: &Value, k: &str| e.get(k).and_then(Value::as_u64);
    let mut cues: Vec<Cue> = (v.get("events").and_then(Value::as_array).into_iter().flatten())
        .filter_map(|e| {
            let start_ms = ms(e, "tStartMs")?;
            let segs = e.get("segs")?.as_array()?;
            let text: String =
                segs.iter().filter_map(|s| s.get("utf8").and_then(Value::as_str)).collect();
            let rows: Vec<String> = text.lines().filter_map(row).collect();
            let end_ms = start_ms.saturating_add(ms(e, "dDurationMs").unwrap_or(0));
            (!rows.is_empty()).then_some(Cue { start_ms, end_ms, rows })
        })
        .collect();
    cues.sort_by_key(|c| c.start_ms);
    cues
}

fn row(text: &str) -> Option<String> {
    let text = text.replace('\u{200b}', "");
    let text = text.trim_matches(|c: char| c.is_whitespace() || matches!(c, '♪' | '♫'));
    // Not the round ones: those hold what the second voice sings.
    let sound = [('[', ']'), ('【', '】')].iter().any(|(open, close)| {
        let inner = text.strip_prefix(*open).and_then(|t| t.strip_suffix(*close));
        inner.is_some_and(|t| !t.contains(*open))
    });
    (!sound && text.chars().any(char::is_alphanumeric)).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::player::PlayerResponse;

    #[test]
    fn a_reply_lists_what_the_uploader_wrote_and_names_the_language_sung() {
        let json = include_str!("../../tests/fixtures/player_web_remix_subtitles.json");
        let subs = serde_json::from_str::<PlayerResponse>(json).unwrap().subtitles().unwrap();
        let langs: Vec<&str> = subs.tracks.iter().map(|t| t.lang.as_str()).collect();
        assert_eq!(langs, ["zh-Hans", "zh-Hant", "en", "ja", "ko"], "the recognised one is out");
        assert!(subs.sung_in("ja") && !subs.sung_in("en"));
        assert!(subs.track("en").unwrap().url.contains("lang=en"));
        assert_eq!(subs.track("fr"), None);
    }

    /// Playback reads the same reply: whatever the subtitles look like, the song has to play.
    #[test]
    fn a_reply_with_odd_subtitles_still_parses() {
        for odd in
            [r#""no""#, "[]", "null", r#"{"playerCaptionsTracklistRenderer":{"captionTracks":7}}"#]
        {
            let json = format!(r#"{{"playabilityStatus":{{"status":"OK"}},"captions":{odd}}}"#);
            let reply: PlayerResponse = serde_json::from_str(&json).unwrap();
            assert_eq!(reply.subtitles(), None, "{odd}");
        }
        let none = r#"{"playabilityStatus":{"status":"OK"}}"#;
        assert_eq!(serde_json::from_str::<PlayerResponse>(none).unwrap().subtitles(), None);
    }

    #[test]
    fn a_track_is_only_asked_for_where_youtube_answers() {
        let at = |u: &str| track_url(u);
        assert!(at("https://www.youtube.com/api/timedtext?v=x&lang=en").is_some());
        assert_eq!(
            at("/api/timedtext?v=x").as_deref(),
            Some("https://www.youtube.com/api/timedtext?v=x")
        );
        assert_eq!(at("https://www.youtube.com/api/timedtext?v=x&exp=xpe"), None);
        assert_eq!(at("https://www.youtube.com/api/timedtext?v=x&exp=a,xpv"), None);
        assert_eq!(at("https://example.com/api/timedtext?v=x"), None);
        assert_eq!(at("https://www.youtube.com.example.com/api/timedtext?v=x"), None);
    }

    #[test]
    fn a_language_is_matched_by_what_its_reader_can_read() {
        let of = |langs: &[&str]| Subtitles {
            sung: None,
            tracks: langs
                .iter()
                .map(|l| SubtitleTrack { lang: (*l).into(), url: (*l).into() })
                .collect(),
        };
        let pick = |have: &[&str], want: &str| of(have).track(want).map(|t| t.lang.clone());
        assert_eq!(pick(&["en-GB", "en"], "en").as_deref(), Some("en"));
        assert_eq!(pick(&["en-GB"], "en").as_deref(), Some("en-GB"));
        assert_eq!(pick(&["pt-BR", "pt-PT"], "pt-PT").as_deref(), Some("pt-PT"));
        assert_eq!(pick(&["zh-CN", "zh-TW"], "zh-Hant").as_deref(), Some("zh-TW"));
        assert_eq!(pick(&["zh-HK"], "zh-Hans"), None);
        assert_eq!(pick(&["iw"], "he").as_deref(), Some("iw"));
        assert_eq!(pick(&["no"], "nb").as_deref(), Some("no"));
        assert_eq!(pick(&["ja-Latn"], "ja"), None, "romaji is a reading");
    }

    #[test]
    fn a_track_reads_as_rows_with_words_in_them() {
        let cues = parse_cues(include_str!("../../tests/fixtures/subtitle_track.json"));
        assert_eq!(cues.len(), 31);
        assert_eq!(cues.iter().map(|c| c.rows.len()).sum::<usize>(), 48);
        assert_eq!((cues[0].start_ms, cues[0].end_ms > 11_774), (11_774, true));

        let odd = r#"{"events":[
            {"tStartMs":5000,"dDurationMs":900,"segs":[{"utf8":"♪ the "},{"utf8":"lamp ♪\n(so low)\n[Music]"}]},
            {"tStartMs":1000,"segs":[{"utf8":"[Music]"}]},
            {"tStartMs":2000,"segs":[{"utf8":"\n"}]},
            {"tStartMs":3000},
            {"tStartMs":4000,"dDurationMs":500,"segs":[{"utf8":"first"}]}]}"#;
        let got = parse_cues(odd);
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].start_ms, got[0].rows.as_slice()), (4000, &["first".to_owned()][..]));
        assert_eq!(got[1].rows, ["the lamp", "(so low)"]);
        assert!(parse_cues("").is_empty() && parse_cues("<html>").is_empty());
    }
}
