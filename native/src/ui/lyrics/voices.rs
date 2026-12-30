//! Singers, background vocals, runs of words and held notes, as the lyrics view lays them out
//! (`lyricvoices.ts`, `lyricmotion.ts`). Pure, worked out once per lyric or per word.

use std::collections::BTreeMap;

use limusic_core::lyrics::{LyricLine, LyricWord};

/// Which side of the lyrics a line sits on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Side {
    #[default]
    Near,
    /// The other singer of a duet.
    Far,
    /// Everyone together.
    Middle,
}

/// When a line's last word ends, its background vocals' included, or 0 for one with no words.
pub fn until(l: &LyricLine) -> u64 {
    l.words.iter().flatten().map(|w| w.end_ms).max().unwrap_or(0)
}

/// The lines being sung at `ms`, in order. `active`, the last one to start, is until the next one
/// starts; one before it is while it still has words to come, sung over the lines after it by
/// another singer or as background vocals.
pub fn sung_at(lines: &[LyricLine], active: isize, ms: f64) -> Vec<usize> {
    let Ok(active) = usize::try_from(active) else { return Vec::new() };
    (0..active)
        .filter(|&i| lines[i].time_ms.is_some() && ms < until(&lines[i]) as f64)
        .chain([active])
        .collect()
}

/// The singer id of a line everyone sings.
const EVERYONE: &str = "v1000";

/// `v2` -> 2. Anything that isn't a singer's id (the group's `v1000` included) is none.
fn singer(agent: Option<&str>) -> Option<u32> {
    let n = agent?.strip_prefix('v')?;
    if n.is_empty() || n.len() > 4 || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    n.parse().ok().filter(|&n| n != 1000)
}

/// A break as the view draws one: no words, and no text or a lone note.
fn is_break(l: &LyricLine) -> bool {
    let text = l.text.trim();
    (text.is_empty() || text == "♪") && l.words.as_ref().is_none_or(|w| w.is_empty())
}

/// Where each line sits, or none when they all sit on the near side. Sides go by the singer's number: the lowest near, the next far, and so on in turn. What
/// everyone sings is in the middle, unless they sing the whole song. One singer alone is not a
/// duet and moves nothing.
pub fn sides(lines: &[LyricLine]) -> Option<Vec<Side>> {
    let mut singers: Vec<u32> = lines.iter().filter_map(|l| singer(l.agent.as_deref())).collect();
    singers.sort_unstable();
    singers.dedup();
    let duet = singers.len() > 1;
    let everyone = |l: &LyricLine| l.agent.as_deref() == Some(EVERYONE);
    let solos = lines.iter().any(|l| !everyone(l) && !is_break(l));
    let out: Vec<Side> = lines
        .iter()
        .map(|l| {
            let n = singer(l.agent.as_deref());
            let far = duet
                && n.is_some_and(|n| singers.iter().position(|&s| s == n).unwrap_or(0) % 2 == 1);
            match everyone(l) && solos {
                true => Side::Middle,
                false if far => Side::Far,
                false => Side::Near,
            }
        })
        .collect();
    out.iter().any(|&s| s != Side::Near).then_some(out)
}

/// The singer's name over the first line of each turn, or none for a lyric that names nobody. A
/// turn is the lines one singer sings in a row; an instrumental break doesn't end it.
pub fn turns(
    lines: &[LyricLine],
    singers: &BTreeMap<String, String>,
) -> Option<Vec<Option<String>>> {
    if singers.is_empty() {
        return None;
    }
    let mut prev: Option<&str> = None;
    let mut any = false;
    let out = lines
        .iter()
        .map(|l| {
            if is_break(l) {
                return None;
            }
            let agent = l.agent.as_deref();
            let name = match agent {
                Some(a) if agent != prev => {
                    singers.get(a).map(|n| n.trim()).filter(|n| !n.is_empty()).map(str::to_owned)
                }
                _ => None,
            };
            prev = agent;
            any |= name.is_some();
            name
        })
        .collect();
    any.then_some(out)
}

/// A run of words as the one text it is laid out as, and where each word's own text sits in it.
/// Words with a space between are joined by one; a word the editor split on `|` ("Psilo|cybin")
/// is glued, so it wraps whole (`groups` in lyricvoices.ts). Pieces of a script written without
/// spaces are glued too: the line breaker breaks kana and CJK between any two of them anyway.
// shortcut: Thai, Lao, Khmer and Myanmar break only at their spaces here, where the web wraps
// between timed words; a zero-width space between such pieces would fix it if a font draws none.
pub fn join(words: &[&LyricWord]) -> (String, Vec<std::ops::Range<usize>>) {
    let mut text = String::new();
    let mut ranges = Vec::with_capacity(words.len());
    let mut spaced = false;
    for w in words {
        let word = w.text.trim();
        if !text.is_empty() && (spaced || w.text.starts_with(char::is_whitespace)) {
            text.push(' ');
        }
        ranges.push(text.len()..text.len() + word.len());
        text.push_str(word);
        spaced = w.text.ends_with(char::is_whitespace);
    }
    (text, ranges)
}

/// A held note: long enough that its letters can light and lift one by one.
const HELD_MS: u64 = 1000;
const MAX_LETTERS: usize = 12;

/// A letter that stands alone: Latin, Greek, Cyrillic, digits, punctuation. A joined script
/// (Arabic, Devanagari, Thai...) split into boxes would lose its shaping, so it lights whole.
pub fn separable(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || c.is_ascii_punctuation()
        || matches!(c,
            '\u{00C0}'..='\u{024F}' | '\u{1E00}'..='\u{1EFF}' | '\u{0370}'..='\u{03FF}'
            | '\u{1F00}'..='\u{1FFF}' | '\u{0400}'..='\u{052F}' | '\u{2010}'..='\u{205E}')
        || mark(c)
}

/// A combining mark: it belongs to the letter before it.
fn mark(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036F}' | '\u{1AB0}'..='\u{1AFF}' | '\u{1DC0}'..='\u{1DFF}'
        | '\u{20D0}'..='\u{20FF}' | '\u{FE20}'..='\u{FE2F}')
}

/// A held word's letters, each with its share of the word's time, or none for a word that lights
/// whole.
pub fn letters(w: &LyricWord) -> Option<Vec<LyricWord>> {
    let text = w.text.trim_end();
    let span = w.end_ms.saturating_sub(w.start_ms);
    if span < HELD_MS || text.is_empty() || !text.chars().all(separable) {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    for c in text.chars() {
        match parts.last_mut() {
            Some(p) if mark(c) => p.push(c),
            _ => parts.push(c.to_string()),
        }
    }
    if parts.len() < 2 || parts.len() > MAX_LETTERS {
        return None;
    }
    let n = parts.len() as u64;
    Some(
        parts
            .into_iter()
            .enumerate()
            .map(|(i, text)| LyricWord {
                text,
                start_ms: w.start_ms + span * i as u64 / n,
                end_ms: w.start_ms + span * (i as u64 + 1) / n,
                bg: w.bg,
            })
            .collect(),
    )
}

/// Kana and Han: written without spaces, sung about a syllable a character.
fn syllabic(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30FF}' | '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}')
}

/// Word timings guessed for each line of a lyric timed only by line ("Guess word timing"), empty
/// for a line that has its own words or nothing to sing. Sung from the line's cue at about 80 ms a
/// letter (a word of four letters in a third of a second, eight words in under three seconds),
/// never past seven eighths of the time to the next line, nor quicker than a second for a short
/// line. Kana and Han light a character at a time, the way their lines are sung.
pub fn guess(lines: &[LyricLine]) -> Vec<Vec<LyricWord>> {
    (0..lines.len()).map(|i| guess_line(lines, i)).collect()
}

/// [`guess`] for line `i` alone.
pub fn guess_line(lines: &[LyricLine], i: usize) -> Vec<LyricWord> {
    let line = &lines[i];
    let text = line.text.trim();
    let has_words = line.words.as_ref().is_some_and(|w| !w.is_empty());
    let Some(start) = line.time_ms.filter(|_| !has_words && !text.is_empty() && text != "♪")
    else {
        return Vec::new();
    };
    let next = lines[i + 1..].iter().filter_map(|l| l.time_ms).find(|&t| t > start);
    let end = match (line.end_time_ms.filter(|&e| e > start), next) {
        (Some(e), Some(n)) => e.min(n),
        (Some(e), None) => e,
        (None, Some(n)) => n,
        (None, None) => start + 3500,
    };
    // Each piece's text (with the space after it, if any) and its weight in letters.
    let mut pieces: Vec<(String, u32)> = Vec::new();
    for token in text.split_whitespace() {
        if let Some((last, _)) = pieces.last_mut() {
            last.push(' ');
        }
        if token.chars().any(syllabic) {
            for c in token.chars() {
                match pieces.last_mut() {
                    // Punctuation and marks ride on the character before them.
                    Some((p, _)) if !syllabic(c) && !p.ends_with(' ') => p.push(c),
                    _ => pieces.push((c.to_string(), 2)),
                }
            }
        } else {
            pieces.push((token.to_owned(), token.chars().count().max(2) as u32));
        }
    }
    let total: u32 = pieces.iter().map(|(_, w)| w).sum();
    // `end` is always past `start`; cues a few ms apart give the words that little.
    let gap = (end - start) as f64;
    let sung = (total as f64 * 80.).max(1000.).min(gap * 0.875);
    let mut at = start as f64;
    let n = pieces.len();
    pieces
        .into_iter()
        .enumerate()
        .map(|(k, (text, w))| {
            let from = at;
            at += sung * w as f64 / total as f64;
            // The last word holds until the next line.
            let to = if k + 1 == n { end as f64 } else { at };
            LyricWord { text, start_ms: from.round() as u64, end_ms: to.round() as u64, bg: false }
        })
        .collect()
}

/// How long a line `rel` lines from the one scrolled to takes to get there (`scrollMs`): the lines
/// ahead of the motion arrive first, the ones trailing it later the further back they are, so the
/// column moves with some give instead of as one block.
pub fn scroll_ms(rel: isize, ahead: bool) -> f32 {
    let n = rel.unsigned_abs() as f32;
    if ahead && n > 0. {
        return 750. + n.min(6.) * 20.;
    }
    750. + (n + 2.).ln() * 80. + (n + 1.) * 20.
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(agent: Option<&str>, words: &[(&str, bool, u64)]) -> LyricLine {
        LyricLine {
            text: "x".into(),
            agent: agent.map(Into::into),
            words: (!words.is_empty()).then(|| {
                words
                    .iter()
                    .map(|&(t, bg, end)| LyricWord { text: t.into(), start_ms: 0, end_ms: end, bg })
                    .collect()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn duets_and_turns() {
        let plain = [line(Some("v1"), &[]), line(Some("v1"), &[])];
        assert_eq!(sides(&plain), None, "one singer moves nothing");
        let duet = [line(Some("v2"), &[]), line(Some("v5"), &[]), line(Some("v1000"), &[])];
        assert_eq!(sides(&duet).unwrap(), [Side::Near, Side::Far, Side::Middle]);
        // One singer and a chorus, the singer named or not.
        for solo in [Some("v1"), None] {
            let v = sides(&[line(solo, &[]), line(Some("v1000"), &[])]).unwrap();
            assert_eq!(v, [Side::Near, Side::Middle]);
        }
        let choir =
            [line(Some("v1000"), &[]), LyricLine { text: "♪".into(), ..Default::default() }];
        assert_eq!(sides(&choir), None, "everyone all the way through moves nothing");

        let names =
            BTreeMap::from([("v1".to_owned(), "Ana".to_owned()), ("v2".into(), " ".into())]);
        let note = LyricLine { text: "♪".into(), ..Default::default() };
        let t = turns(
            &[line(Some("v1"), &[]), note, line(Some("v1"), &[]), line(Some("v2"), &[])],
            &names,
        );
        assert_eq!(t, Some(vec![Some("Ana".into()), None, None, None]), "a break keeps the turn");
        assert_eq!(turns(&plain, &BTreeMap::new()), None);
    }

    #[test]
    fn a_line_is_sung_until_its_last_word_ends() {
        let at = |t: Option<u64>, words: &[(&str, bool, u64)]| LyricLine {
            time_ms: t,
            ..line(None, words)
        };
        let lines = [
            at(None, &[("untimed", false, 99_000)]),
            // Held under the next two lines, then background vocals over the start of the last.
            at(Some(1000), &[("held ", false, 6000)]),
            at(Some(2000), &[("short", false, 2500)]),
            at(Some(3000), &[("lead ", false, 4000), ("(answer)", true, 7500)]),
            at(Some(7000), &[]),
        ];
        let sung = |active, ms| sung_at(&lines, active, ms);
        assert!(sung(-1, 500.).is_empty(), "before the first line");
        assert_eq!(sung(1, 1000.), [1]);
        assert_eq!(sung(2, 2400.), [1, 2], "two singers at once");
        assert_eq!(sung(2, 2900.), [1, 2], "the last to start, until the next one");
        assert_eq!(sung(3, 3000.), [1, 3], "the short one is over, the held one is not");
        assert_eq!(sung(3, 6000.), [3]);
        assert_eq!(sung(4, 7000.), [3, 4]);
        assert_eq!(sung(4, 7500.), [4]);
    }

    #[test]
    fn groups_and_letters() {
        let w = |t: &str| LyricWord { text: t.into(), start_ms: 0, end_ms: 1200, bg: false };
        let (a, b, c) = (w("Psilo"), w("cybin "), w("now "));
        let (text, at) = join(&[&a, &b, &c]);
        assert_eq!(text, "Psilocybin now", "a split word is glued, the last space dropped");
        assert_eq!(at, vec![0..5, 5..10, 11..14]);
        let (k1, k2) = (w("夜"), w(" 空"));
        assert_eq!(join(&[&k1, &k2]), ("夜 空".to_owned(), vec![0..3, 4..7]), "a leading space");

        let held = letters(&w("Love ")).unwrap();
        assert_eq!(held.iter().map(|l| l.text.as_str()).collect::<String>(), "Love");
        assert_eq!((held[0].start_ms, held[3].end_ms), (0, 1200));
        assert!(letters(&LyricWord { end_ms: 400, ..w("Love") }).is_none(), "short");
        assert!(letters(&w("حب")).is_none(), "joined script");
        assert_eq!(letters(&w("cafe\u{301}")).unwrap().len(), 4, "a mark stays on its letter");

        assert!(scroll_ms(-2, true) < scroll_ms(2, false));
        assert_eq!(scroll_ms(9, true), 870.);
    }

    #[test]
    fn guessed_timings() {
        let at = |t: Option<u64>, text: &str| LyricLine {
            time_ms: t,
            text: text.into(),
            ..Default::default()
        };
        let lines = [
            at(Some(1000), "  I  love you "),
            at(Some(5000), "夜空に、星"),
            at(Some(6000), "♪"),
            at(None, "untimed"),
            at(Some(9000), "Hold on"),
            line(None, &[("timed ", false, 10)]),
        ];
        let g = guess(&lines);
        let words: Vec<&LyricWord> = g[0].iter().collect();
        assert_eq!(join(&words).0, "I love you", "the line's own text, spaces evened");
        assert_eq!(g[0][0].start_ms, 1000, "sung from the cue");
        assert!(g[0].windows(2).all(|w| w[0].end_ms == w[1].start_ms), "one after another");
        assert!(g[0][1].end_ms - g[0][1].start_ms > g[0][0].end_ms - g[0][0].start_ms);
        // Ten letters: under a second, so a second; the last word holds to the next line.
        assert_eq!((g[0][2].start_ms, g[0][2].end_ms), (1667, 5000));

        let kana: Vec<&str> = g[1].iter().map(|w| w.text.as_str()).collect();
        assert_eq!(kana, ["夜", "空", "に、", "星"], "a character at a time, the comma riding");
        assert!(g[1][3].start_ms < 5000 + 875, "never past 7/8 of a one-second gap");
        assert!(g[2].is_empty() && g[3].is_empty() && g[5].is_empty());
        assert_eq!(g[4].last().unwrap().end_ms, 9000 + 3500, "the last line gets a few seconds");
        let tight = guess(&[at(Some(1000), "a b c d"), at(Some(1010), "next")]);
        assert!(
            tight[0].iter().all(|w| w.start_ms <= w.end_ms && w.end_ms <= 1010),
            "cues 10 ms apart keep every word inside them: {:?}",
            tight[0]
        );
    }
}
