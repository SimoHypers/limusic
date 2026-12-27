//! A long upload's chapters: the timestamp list its uploader wrote in the description (#852). Only
//! theirs, never one out of a comment: that would cost a request per song and may be a joke.

use std::ops::Range;
use std::sync::Arc;

use crate::state::AppState;

/// The shortest track asked about, in seconds. The description comes with no reply the player gets,
/// so it costs a request of its own, and a song has no chapters.
pub const LONG: f64 = 600.;
/// Fewer than YouTube's own least are times in a text, not a list.
const FEWEST: usize = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct Chapter {
    /// Seconds into the track.
    pub at: f64,
    pub title: String,
}

/// The chapters of `video_id`, `secs` long, or `None` when YouTube could not be asked. One request for
/// a long track of YouTube's, none otherwise.
pub async fn of(state: &Arc<AppState>, video_id: &str, secs: f64) -> Option<Vec<Chapter>> {
    if secs < LONG || crate::local::is_local_song(video_id) {
        return Some(Vec::new());
    }
    match state.it.description(state.clients.get("WEB")?, video_id).await {
        Ok(text) => Some(parse(&text.unwrap_or_default(), secs)),
        Err(e) => {
            tracing::debug!(video_id, "no description for the chapters: {e}");
            None
        }
    }
}

/// The first list of lines with a timecode each that starts at 0:00 and only goes up, as YouTube
/// reads one. What is left of the line is the title; the end of a range (`0:00 - 3:25`) goes with
/// the start.
pub fn parse(text: &str, secs: f64) -> Vec<Chapter> {
    let mut list: Vec<Chapter> = Vec::new();
    for line in text.lines() {
        let codes = timecodes(line, secs);
        let Some(&(_, at)) = codes.first() else { continue };
        if list.last().map_or(at != 0., |last| at <= last.at) {
            if list.len() >= FEWEST {
                break;
            }
            list.clear();
            if at != 0. {
                continue;
            }
        }
        let title = title(line, &codes);
        if !title.is_empty() && at < secs {
            list.push(Chapter { at, title });
        }
    }
    if list.len() < FEWEST {
        list.clear();
    }
    list
}

/// `line` without its timecodes and what set them apart.
fn title(line: &str, codes: &[(Range<usize>, f64)]) -> String {
    let mut out = String::with_capacity(line.len());
    let mut from = 0;
    for (r, _) in codes {
        out.push_str(&line[from..r.start]);
        from = r.end;
    }
    out.push_str(&line[from..]);
    for empty in ["()", "[]", "( - )", "[ - ]", "(-)", "[-]"] {
        out = out.replace(empty, " ");
    }
    let mark = |c: char| c.is_whitespace() || "-\u{2013}\u{2014}|:•·.,→►▶~*".contains(c);
    out.trim_start_matches(|c| mark(c) || ")]".contains(c))
        .trim_end_matches(|c| mark(c) && c != '.' || "([".contains(c))
        .to_owned()
}

/// The timecodes in a comment or a description (`splitTimecodes`): `m:ss` or `h:mm:ss` standing alone, not glued
/// to a word, a digit, a colon or a decimal point, so "12:30pm", "v1:23" and "10:20:30:40" stay
/// text. One past `max_secs` stays text too when the length is known (> 0), which keeps a "12:30"
/// meaning lunch from jumping in a three-minute song. Byte ranges, with their seconds.
pub fn timecodes(text: &str, max_secs: f64) -> Vec<(Range<usize>, f64)> {
    let b = text.as_bytes();
    // Any letter counts, so "é1:23" and "1:23秒" stay text (the web's \w is ASCII only).
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let starts = b[i].is_ascii_digit()
            && (i == 0 || !(word(text[..i].chars().next_back()) || b":.".contains(&b[i - 1])));
        if !starts {
            i += 1;
            continue;
        }
        // A clock is the whole run of digits and colons from here, and never runs into a word.
        let end = i + b[i..].iter().take_while(|c| c.is_ascii_digit() || **c == b':').count();
        // Nor into a decimal ("1:23.5"); a full stop ending the sentence is fine.
        let decimal = b.get(end) == Some(&b'.') && b.get(end + 1).is_some_and(u8::is_ascii_digit);
        if word(text[end..].chars().next()) || decimal {
            i = end;
            continue;
        }
        let parts: Vec<&str> = text[i..end].split(':').collect();
        let secs = match parts.as_slice() {
            [m, s] if (1..=3).contains(&m.len()) && s.len() == 2 => clock(None, m, s),
            [h, m, s] if (1..=2).contains(&h.len()) && m.len() == 2 && s.len() == 2 => {
                clock(Some(h), m, s)
            }
            _ => None,
        };
        if let Some(secs) = secs.filter(|s| max_secs <= 0. || *s <= max_secs) {
            out.push((i..end, secs));
        }
        i = end;
    }
    out
}

/// Seconds of a clock; none for a second past 59 (`1:75`), or a minute past 59 when hours lead
/// it. A bare `m:ss` may run past an hour of minutes, as the web allows.
fn clock(h: Option<&str>, m: &str, s: &str) -> Option<f64> {
    let hours = match h {
        Some(h) => h.parse::<u32>().ok()?,
        None => 0,
    };
    let (m, s) = (m.parse::<u32>().ok()?, s.parse::<u32>().ok()?);
    (s < 60 && (h.is_none() || m < 60)).then(|| f64::from(hours * 3600 + m * 60 + s))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str, max: f64) -> Vec<(&str, f64)> {
        timecodes(text, max).into_iter().map(|(r, s)| (&text[r], s)).collect()
    }

    #[test]
    fn timecodes_are_clocks_standing_alone() {
        assert_eq!(found("1:23 is the drop", 0.), [("1:23", 83.)]);
        assert_eq!(found("at 1:02:03!", 0.), [("1:02:03", 3723.)]);
        assert_eq!(found("123:45", 0.), [("123:45", 7425.)]);
        assert_eq!(found("(0:45) and 2:10.", 0.), [("0:45", 45.), ("2:10", 130.)]);
        for text in [
            "12:30pm",
            "v1:23abc",
            "1.5:30",
            "10:20:30:40",
            "1:75",
            "1:2:03",
            "a1:23",
            "é1:23",
            "1:23秒",
            "1:23.5",
        ] {
            assert!(found(text, 0.).is_empty(), "{text}");
        }
    }

    #[test]
    fn a_timecode_past_the_track_stays_text() {
        assert_eq!(found("12:30 lunch, 1:10 chorus", 180.), [("1:10", 70.)]);
    }

    #[test]
    fn ranges_land_on_char_boundaries() {
        assert_eq!(found("é 1:23 ü", 0.), [("1:23", 83.)]);
    }

    #[test]
    fn a_real_description_gives_its_tracklist() {
        let page = include_str!("../../innertube/tests/fixtures/next_web_description.json");
        let page = serde_json::from_str(page).unwrap();
        let text = innertube::models::metadata::parse_description(&page).unwrap();
        let list = parse(&text, 3674.);
        assert_eq!(list.len(), 28);
        assert_eq!(list[0], Chapter { at: 0., title: "Intro".into() });
        assert_eq!(list[1], Chapter { at: 15., title: "WYS - Snowman".into() });
        assert_eq!(list[27].at, 3486.);
    }

    #[test]
    fn a_list_is_read_however_it_is_written() {
        let titles = |text: &str| -> Vec<(f64, String)> {
            parse(text, 4000.).into_iter().map(|c| (c.at, c.title)).collect()
        };
        let want = |rows: &[(f64, &str)]| -> Vec<(f64, String)> {
            rows.iter().map(|(at, t)| (*at, (*t).to_owned())).collect()
        };
        assert_eq!(
            titles("Songs:\n1. One (0:00)\n2. Two (Live) - 4:10\n3. Three - 1:02:03"),
            want(&[(0., "1. One"), (250., "2. Two (Live)"), (3723., "3. Three")])
        );
        assert_eq!(
            titles("0:00 - 3:20 | One\n\n3:20 - 5:00 | Two\n(5:00) Three"),
            want(&[(0., "One"), (200., "Two"), (300., "Three")])
        );
        // The first list only: a second one starts over.
        assert_eq!(titles("0:00 a\n1:00 b\n2:00 c\n0:00 d\n1:00 e\n2:00 f\n3:00 g").len(), 3);
        // A stray time ahead of the list does not hide it.
        assert_eq!(titles("Premiere at 0:00 GMT\n0:00 a\n1:00 b\n2:00 c").len(), 3);
    }

    #[test]
    fn times_in_a_text_are_no_chapters() {
        for text in [
            "",
            "0:00 a\n1:00 b",
            "My favourite part is 1:23\nand 2:34\nand 3:45",
            "0:00 a\n2:00:00 past the end\n1:00 b",
        ] {
            assert!(parse(text, 600.).is_empty(), "{text}");
        }
    }
}
