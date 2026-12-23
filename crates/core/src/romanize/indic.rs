//! The Brahmic scripts of India, spelled the way lyric sites and film titles spell them
//! ("zindagi", "kaadhal"), not in a scholar's diacritics.
//!
//! Their Unicode blocks are laid out alike, so a letter is its offset in its block and one table
//! reads all nine. What differs is how a language says them:
//! - Hindi, Marathi, Nepali, Bengali, Punjabi and Gujarati write a vowel after every consonant and
//!   leave many unsaid (`drop_silent`).
//! - Tamil has one letter for k and g, its neighbours decide (`tamil`).
//! - Bengali says the unwritten vowel "o" and makes no long ones.
// shortcut: spelling and neighbours only, no dictionary. A compound can lose the vowel at its seam
// (हमसफ़र reads "hamasfar"). A word list for the common ones, if readers trip on them.

const BENGALI: u32 = 1;
const GURMUKHI: u32 = 2;
const GUJARATI: u32 = 3;
const ODIA: u32 = 4;
const TAMIL: u32 = 5;
const MALAYALAM: u32 = 8;

/// Added to a consonant's offset when it carries the dot (nukta) that makes क q, ज z, फ f.
const DOT: u8 = 0x80;
/// The vowel a consonant has when none is written.
const UNWRITTEN: Sound = Sound::Vowel(0);

const K: u8 = 0x15;
const NG: u8 = 0x19;
const CH: u8 = 0x1A;
const CHH: u8 = 0x1B;
const J: u8 = 0x1C;
const NY: u8 = 0x1E;
/// Retroflex, as in Tamil பாட்டு.
const TT: u8 = 0x1F;
const NN: u8 = 0x23;
const T: u8 = 0x24;
const N: u8 = 0x28;
const P: u8 = 0x2A;
const B: u8 = 0x2C;
const M: u8 = 0x2E;
const Y: u8 = 0x2F;
const R: u8 = 0x30;
const RR: u8 = 0x31;
const L: u8 = 0x32;
const LL: u8 = 0x33;
const ZH: u8 = 0x34;
const V: u8 = 0x35;
const S: u8 = 0x38;

const E: u8 = 0x0F;

/// From offset 0x15 (क) to 0x39 (ह).
const CONSONANTS: [&str; 37] = [
    "k", "kh", "g", "gh", "ng", "ch", "chh", "j", "jh", "ny", "t", "th", "d", "dh", "n", "t", "th",
    "d", "dh", "n", "n", "p", "ph", "b", "bh", "m", "y", "r", "r", "l", "l", "zh", "v", "sh", "sh",
    "s", "h",
];

/// A letter's block (`BENGALI`, ...) and its offset there, for letters and vowel signs. Digits and
/// the danda, which every script borrows from Devanagari, are not letters.
fn letter(c: char) -> Option<(u32, u8)> {
    let at = (c as u32).checked_sub(0x900).filter(|at| *at < 9 * 0x80)?;
    let off = (at % 0x80) as u8;
    (!matches!(off, 0x64..=0x6F)).then_some((at / 0x80, off))
}

fn joiner(c: char) -> bool {
    matches!(c, '\u{200C}' | '\u{200D}')
}

pub(super) fn has(text: &str) -> bool {
    text.chars().any(|c| letter(c).is_some())
}

/// What each char of `text` reads as, a word's reading shared out over its own chars so a word cut
/// into syllables keeps it. Anything in another script is itself.
pub(super) fn read(text: &[char]) -> Vec<String> {
    let mut out: Vec<String> = text.iter().map(char::to_string).collect();
    let mut i = 0;
    while i < text.len() {
        let Some((script, _)) = letter(text[i]) else {
            match text[i] as u32 {
                0x964 | 0x965 => out[i] = ".".into(),
                c @ 0x966..0xD80 if c % 0x80 >= 0x66 => out[i] = (c % 0x80 - 0x66).to_string(),
                _ => {}
            }
            i += 1;
            continue;
        };
        let start = i;
        while i < text.len()
            && (joiner(text[i]) || letter(text[i]).is_some_and(|(s, _)| s == script))
        {
            out[i].clear();
            i += 1;
        }
        spell(script, &sounds(script, &text[start..i]), &mut out[start..i]);
    }
    out
}

/// `read` for a line cut into words, one reading a word.
pub(super) fn read_words(words: &[String]) -> Vec<String> {
    let chars: Vec<char> = words.concat().chars().collect();
    let mut read = read(&chars).into_iter();
    words.iter().map(|w| read.by_ref().take(w.chars().count()).collect()).collect()
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Sound {
    /// By offset, `DOT` added for a dotted one.
    Consonant(u8),
    /// By the offset of its letter (a sign counts as the letter), 0 for `UNWRITTEN`.
    Vowel(u8),
    /// By offset: 1 the moon dot, 2 the plain one.
    Nasal(u8),
    /// Visarga, and Tamil's aytham.
    Breath,
    /// Gurmukhi's addak: the next consonant is said twice.
    Double,
}

use Sound::{Breath, Consonant, Double, Nasal, Vowel};

/// A word's sounds in order, each with the char it is written at.
fn sounds(script: u32, word: &[char]) -> Vec<(usize, Sound)> {
    let mut s: Vec<(usize, Sound)> = Vec::new();
    for (i, &c) in word.iter().enumerate() {
        let Some((_, off)) = letter(c) else { continue };
        // Some signs can be typed as two halves: ெ then ா is ொ.
        let whole = match (s.last().map(|l| l.1), off) {
            (Some(Vowel(0x0E | E)), 0x3E) | (Some(Vowel(0x0E)), 0x42) => Some(0x13),
            (Some(Vowel(0x0E | E)), 0x56) => Some(0x10),
            (Some(Vowel(0x0E | E)), 0x57) => Some(0x14),
            (Some(Vowel(0x07)), 0x55) => Some(0x08),
            _ => None,
        };
        if let Some(v) = whole {
            s.pop();
            s.push((i, Vowel(v)));
            continue;
        }
        let open = s.last().is_some_and(|l| l.1 == UNWRITTEN);
        let mut consonant = |c: u8| s.extend([(i, Consonant(c)), (i, UNWRITTEN)]);
        match off {
            // Letters only some scripts have, at the end of their block.
            0x4E if script == BENGALI => s.push((i, Consonant(T))),
            0x70 if script == BENGALI => consonant(R),
            0x71 if script == BENGALI || script == ODIA => consonant(V),
            // Marathi's ॲ, the ऍ of other Hindi keyboards.
            0x72 if script == 0 => s.push((i, Vowel(0x0D))),
            // ਤੂੰ and ਨੂੰ are "tu" and "nu": at the end after a long u it is not said.
            0x70 if script == GURMUKHI => {
                if i + 1 < word.len() || s.last().map(|l| l.1) != Some(Vowel(0x0A)) {
                    s.push((i, Nasal(2)));
                }
            }
            0x71 if script == GURMUKHI => s.push((i, Double)),
            0x7A..=0x7F if script == MALAYALAM => {
                s.push((i, Consonant([NN, N, R, L, LL, K][off as usize - 0x7A])));
            }
            0x58..=0x5F if script < TAMIL => {
                consonant([K, 0x16, 0x17, J, 0x21, 0x22, 0x2B, Y][off as usize - 0x58] | DOT);
            }
            0x01 | 0x02 => s.push((i, Nasal(off))),
            0x03 => s.push((i, Breath)),
            0x05..=0x14 => s.push((i, Vowel(off))),
            0x15..=0x39 => consonant(off),
            0x3C if open => {
                let at = s.len() - 2;
                if let Consonant(c) = &mut s[at].1 {
                    *c |= DOT;
                }
            }
            0x3E..=0x4C if open => {
                s.pop();
                s.push((i, Vowel(off - 0x38)));
            }
            // Malayalam's au sign.
            0x57 if open => {
                s.pop();
                s.push((i, Vowel(0x14)));
            }
            0x4D if open => {
                s.pop();
                // Malayalam ends a word on a short u it writes as no vowel: അത് is "athu".
                if script == MALAYALAM && i + 1 == word.len() {
                    s.push((i, Vowel(0x09)));
                }
            }
            0x50 => s.extend([(i, Vowel(0x13)), (i, Consonant(M))]),
            _ => {}
        }
    }
    if script <= GUJARATI {
        drop_silent(script, &mut s);
    }
    s
}

/// The unwritten vowels nobody says: the last one of a word (नाम is "naam"), and from the end
/// back, one between a spoken vowel and a consonant that has its own (करना is "karna").
fn drop_silent(script: u32, s: &mut Vec<(usize, Sound)>) {
    let vowel = |x: Option<&(usize, Sound)>| matches!(x, Some((_, Vowel(_))));
    for i in (1..s.len()).rev() {
        if s[i].1 != UNWRITTEN {
            continue;
        }
        let silent = if i + 1 == s.len() {
            s[..i].iter().any(|x| vowel(Some(x))) && !held(script, &s[..i])
        } else {
            // बेवफ़ा, बेक़रार: the prefix "be" leaves the word after it whole.
            let after_be = i == 3 && s[0].1 == Consonant(B) && s[1].1 == Vowel(E);
            i >= 2
                && vowel(s.get(i - 2))
                && matches!(s[i + 1].1, Consonant(_))
                && vowel(s.get(i + 2))
                && !(after_be && script != BENGALI)
        };
        if silent {
            s.remove(i);
        }
    }
}

/// A word ending in consonants that cannot be said without a vowel after them: मित्र is "mitra",
/// दर्द is "dard".
fn held(script: u32, s: &[(usize, Sound)]) -> bool {
    let [.., (_, Consonant(before)), (_, Consonant(last))] = s else { return false };
    script == BENGALI
        || *last == CHH
        || matches!(*last, Y | R | L | V | NN) && last != before && *before != R
}

/// Each sound in Latin, added to the char it is written at.
fn spell(script: u32, s: &[(usize, Sound)], out: &mut [String]) {
    let north = script <= GUJARATI;
    let vowels = s.iter().filter(|x| matches!(x.1, Vowel(_))).count();
    for (i, &(at, sound)) in s.iter().enumerate() {
        let prev = i.checked_sub(1).map(|p| s[p].1);
        let next = s.get(i + 1).map(|n| n.1);
        let last = next.is_none();
        // A long vowel is written long, but not where a word trails off: "mera", "zindagi". One
        // that is all the word has stays long in the south ("vaa"), and anywhere on its own.
        let trails = last && (vowels > 1 || north) && s.len() > 1;
        let latin = match sound {
            Vowel(v) if script == BENGALI => match v {
                0 | 0x05 => "o",
                0x06 => "a",
                0x07 | 0x08 => "i",
                0x09 | 0x0A => "u",
                0x10 => "oi",
                0x14 => "ou",
                _ => vowel(v),
            },
            Vowel(v) => {
                // लिए is "liye", गई is "gayi".
                if north
                    && match prev {
                        Some(Vowel(0x07 | 0x08)) => matches!(v, 0x06 | E | 0x13),
                        Some(Vowel(0 | 0x05 | 0x06)) => matches!(v, 0x08 | E),
                        _ => false,
                    }
                {
                    out[at].push('y');
                }
                // नहीं is "nahin", and a long i gives way before another vowel.
                let nasal_end = matches!(next, Some(Nasal(_))) && i + 2 == s.len();
                let before_vowel = matches!(next, Some(Vowel(_)));
                match v {
                    0x06 if trails => "a",
                    0x08 if trails || north && (nasal_end && vowels > 1 || before_vowel) => "i",
                    0x0A if trails => "u",
                    _ => vowel(v),
                }
            }
            Nasal(2) if script == BENGALI => "ng",
            // में is "mein".
            Nasal(_) if last && north && prev == Some(Vowel(E)) => "in",
            Nasal(_) => match next {
                Some(Consonant(P..=M)) => "m",
                Some(Consonant(K..=0x29)) => "n",
                _ if north => "n",
                _ => "m",
            },
            Breath if script == TAMIL && next == Some(Consonant(P)) => "",
            Breath => "h",
            Double => match next {
                Some(Consonant(c)) => &consonant(script, c, None, None)[..1],
                _ => "",
            },
            Consonant(c) => {
                let latin = consonant(script, c, prev, next);
                match next {
                    // Said twice, written once and a bit: अच्छा is "achchha" to a machine.
                    Some(Consonant(n)) if latin.len() > 1 && (n == c || (c, n) == (CH, CHH)) => {
                        &latin[..1]
                    }
                    _ => latin,
                }
            }
        };
        out[at].push_str(latin);
    }
}

fn vowel(v: u8) -> &'static str {
    match v {
        0 | 0x05 => "a",
        0x06 => "aa",
        0x07 => "i",
        0x08 => "ee",
        0x09 => "u",
        0x0A => "oo",
        0x0B | 0x0C => "ri",
        0x0D..=0x0F => "e",
        0x10 => "ai",
        0x14 => "au",
        _ => "o",
    }
}

fn consonant(script: u32, c: u8, prev: Option<Sound>, next: Option<Sound>) -> &'static str {
    let (before, after) = (consonant_of(prev), consonant_of(next));
    match c {
        // The nasal of ka's and cha's own rows is an n before them, and one sound when doubled.
        NG | NY if after == Some(c) => "",
        NG | NY if after.is_some_and(|n| (K..=0x1D).contains(&n)) => "n",
        // ज्ञान is "gyaan" in the north, "gnaan" in the south.
        J if after == Some(NY) => "g",
        NY if before == Some(J) => match script {
            0..=GUJARATI => "y",
            _ => "n",
        },
        _ if script == TAMIL => tamil(c, prev, next),
        _ if script == MALAYALAM => match c {
            NY => "nj",
            T => "th",
            TT if matches!((prev, next), (Some(Vowel(_)), Some(Vowel(_)))) => "d",
            // മാറ്റം is "maattam", എന്റെ is "ente".
            RR if after == Some(RR) || matches!(before, Some(RR | N)) => "t",
            // കണ്ടു is "kandu", അമ്പിളി is "ambili".
            TT if before == Some(NN) => "d",
            P if before == Some(M) => "b",
            _ => plain(c),
        },
        _ if script == BENGALI => match c {
            Y if before.is_none() => "j",
            S if matches!(after, None | Some(B)) => "sh",
            // জ্বলে is "jole".
            B if before.is_some_and(|b| !matches!(b, B | M | R | L)) => "",
            0xA1 => "r",
            0xA2 => "rh",
            _ => plain(c),
        },
        _ => plain(c),
    }
}

fn consonant_of(s: Option<Sound>) -> Option<u8> {
    match s {
        Some(Consonant(c)) => Some(c),
        _ => None,
    }
}

fn plain(c: u8) -> &'static str {
    match c {
        0x95 => "q",
        0x97 => "gh",
        0x9C => "z",
        0xAB => "f",
        0xB8 => "sh",
        _ => CONSONANTS[(c & !DOT) as usize - K as usize],
    }
}

/// Tamil writes k and g, t and d, p and b with one letter: hard when doubled or against another
/// hard one, soft between vowels and after a nasal or an r or l.
fn tamil(c: u8, prev: Option<Sound>, next: Option<Sound>) -> &'static str {
    let (first, hard, soft, after_nasal) = match c {
        K => ("k", "k", "g", "g"),
        CH => ("s", "ch", "s", "j"),
        // Only borrowed words open with it: டா is "daa".
        TT => ("d", "t", "d", "d"),
        T => ("th", "th", "dh", "dh"),
        P => ("p", "p", "b", "b"),
        RR => ("r", "r", "r", "dr"),
        _ => return plain(c),
    };
    match prev {
        // ஃப is how Tamil writes f.
        Some(Breath) if c == P => "f",
        _ if next == Some(Consonant(c)) => match prev {
            // Doubled after an r (பார்த்தேன்): "paarthen".
            Some(Consonant(_)) => "",
            // காற்று is "kaatru".
            _ if c == RR => "t",
            _ => hard,
        },
        None => first,
        Some(Consonant(NG | NY | NN | N | 0x29 | M)) => after_nasal,
        Some(Vowel(_) | Consonant(Y | R | L | LL | ZH)) if matches!(next, Some(Vowel(_))) => soft,
        _ => hard,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(pairs: &[(&str, &str)]) {
        for (text, want) in pairs {
            let got = read(&text.chars().collect::<Vec<_>>()).concat();
            assert_eq!(got, *want, "{text}");
        }
    }

    #[test]
    fn hindi_drops_the_vowels_nobody_says() {
        check(&[
            ("ज़िंदगी", "zindagi"),
            // The dotted letter as one char and as two.
            ("\u{95B}रा ज\u{93C}रा", "zara zara"),
            ("करना धड़कन समझना", "karna dhadkan samajhna"),
            ("दर्द मित्र न", "dard mitra na"),
            ("बेवफ़ा बेक़रार", "bevafa beqaraar"),
            ("मैं में नहीं हूँ", "main mein nahin hoon"),
            ("लिए गई आओ", "liye gayi aao"),
            ("अच्छा ज्ञान", "acchha gyaan"),
            ("१२ है।", "12 hai."),
        ]);
    }

    #[test]
    fn tamil_letters_are_hard_or_soft_by_their_neighbours() {
        check(&[
            ("காதல் கொஞ்சம் அன்பு", "kaadhal konjam anbu"),
            ("பாட்டு காற்று என்று", "paattu kaatru endru"),
            ("பார்த்தேன் வாழ்க்கை", "paarthen vaazhkai"),
            ("ஃபோன் டா நீ அம்மா", "fon daa nee amma"),
        ]);
    }

    #[test]
    fn the_other_scripts_read_by_the_same_table() {
        check(&[
            ("ਸੋਹਣੀ ਜੱਟ ਮੁੰਡਾ ਤੂੰ", "sohni jatt munda tu"),
            ("પ્રેમ તને", "prem tane"),
            ("আমি তোমাকে ভালোবাসি জ্বলে", "ami tomake bhalobashi jole"),
            ("ప్రేమ సంతోషం", "prema santosham"),
            ("ಕನ್ನಡ ಪ್ರೀತಿ", "kannada preeti"),
            ("എന്റെ ഞങ്ങൾ അത് കണ്ടു", "ente njangal athu kandu"),
        ]);
    }

    #[test]
    fn a_sign_typed_in_two_halves_reads_as_the_whole_one() {
        check(&[
            ("\u{BAA}\u{BC6}\u{BBE} \u{BAA}\u{BCA}", "po po"),
            ("\u{BAA}\u{BC6}\u{BD7} \u{BAA}\u{BCC}", "pau pau"),
            ("\u{995}\u{9C7}\u{9BE} \u{995}\u{9CB}", "ko ko"),
            ("\u{C95}\u{CC6}\u{CC2}\u{CD5} \u{C95}\u{CCB}", "ko ko"),
            ("\u{C95}\u{CC6}\u{CD6} \u{C95}\u{CC8}", "kai kai"),
        ]);
    }

    #[test]
    fn letters_one_language_adds_are_read() {
        check(&[("\u{B71}ାର", "vaara"), ("\u{972}प", "ep")]);
    }

    #[test]
    fn a_word_cut_into_syllables_reads_as_the_whole_one() {
        let words = ["धड़", "कन ", "Baby ", "जा", "नम"].map(String::from);
        assert_eq!(read_words(&words), ["dhad", "kan ", "Baby ", "jaa", "nam"]);
        // A joiner outside these scripts is left alone.
        assert_eq!(read_words(&["👩\u{200D}🎤".into()]), ["👩\u{200D}🎤"]);
    }
}
