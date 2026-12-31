//! Wire types for Limusic Friends, shared by the app (`crates/core/src/friends.rs`) and the server
//! (`crates/friends-server`). Actions go over HTTP, everything live over one WebSocket, both JSON.
//!
//! Two rules hold for as long as any released app speaks this. A field is added, never changed or
//! removed. A message type or an item kind the reader does not know is skipped, never an error.

use listen_protocol::google_image;
pub use listen_protocol::Track;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};

pub const VERSION: u32 = 1;

pub const NAME_MAX: usize = 24;
/// The line of text next to a status.
pub const NOTE_MAX: usize = 80;
/// How many colours a face can have; `Face::tint` counts below it.
pub const TINTS: u8 = 8;
/// A profile picture as uploaded: a square JPEG the app made itself.
pub const PHOTO_MAX_BYTES: usize = 48 * 1024;
pub const PHOTO_SIDE: u32 = 256;
/// Easy to raise. Lowered, people are over it already.
pub const FRIENDS_MAX: usize = 50;
/// Friends one song can go to at once.
pub const SEND_MAX: usize = 10;
/// How long a room invite and a "can I listen with you" stay open.
pub const ROOM_SECS: i64 = 10 * 60;
pub const KNOCK_SECS: i64 = 5 * 60;

/// What stands for a person: their picture, or a cover they picked, or their first letter on a
/// colour. The first one there wins.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Face {
    #[serde(default)]
    pub tint: u8,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "read_cover")]
    pub cover: Option<String>,
    /// The id of an uploaded picture (`GET /v1/photos/{id}`). Only the server sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo: Option<String>,
}

fn read_cover<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.filter(|u| u.len() <= 512 && google_image(u)))
}

/// How a person appears. For a friend, what the server makes of it: `Off` is offline and invisible
/// alike, and the reader is never told which. For `Me`, what the person picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Off,
    Idle,
    /// Do not disturb: their app shows no pop-ups about friends.
    Dnd,
    #[serde(other)]
    On,
}

fn on() -> Status {
    Status::On
}

/// A song a friend plays, or played last. `at` is unix seconds: when it started, or when it ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Song {
    pub track: Track,
    pub at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Me {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub face: Face,
    /// Friends see what this person plays.
    #[serde(default)]
    pub sharing: bool,
    #[serde(default = "on")]
    pub status: Status,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Friend {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub face: Face,
    /// Whether this friend sees what the reader plays.
    #[serde(default)]
    pub shows: bool,
    #[serde(default)]
    pub status: Status,
    /// Empty while they are off.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now: Option<Song>,
    /// The last song, for a day after it ended. Someone who hides sends neither, and so does
    /// someone who played nothing: the reader cannot tell which.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<Song>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Song,
    /// An open Listen Together room, or the answer to a knock.
    Room,
    /// "Can I listen with you?"
    Knock,
    /// Someone opened the reader's link.
    Friend,
    #[default]
    #[serde(other)]
    Unknown,
}

/// Something that waits for the reader until they dismiss it or it runs out.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    /// The sender's id. Their name and face come with the friend.
    pub from: String,
    pub kind: ItemKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<Track>,
    /// A Listen Together invite, as the app's own link code writes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite: Option<String>,
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    /// The first message on every socket. `app` is like `desktop/2.2.0`.
    Hello {
        v: u32,
        key: String,
        #[serde(default)]
        app: String,
        /// As in [`ClientMessage::Idle`].
        #[serde(default)]
        idle: bool,
    },
    /// This device plays `track` now. The newest one of a person's devices counts.
    Song {
        track: Track,
    },
    /// Nothing plays here any more. `forget` drops the last song too (a private session).
    Stopped {
        #[serde(default)]
        forget: bool,
    },
    /// Nobody used this device for a while, or somebody does again. A person is idle once all of
    /// their devices are.
    Idle {
        on: bool,
    },
    Dismiss {
        id: String,
    },
    Ping,
    #[serde(other)]
    Unknown,
}

/// A list without the entries this reader cannot make out: one of them must not cost all the others.
fn readable<'de, D: Deserializer<'de>, T: DeserializeOwned>(d: D) -> Result<Vec<T>, D::Error> {
    let all = Vec::<serde_json::Value>::deserialize(d)?;
    Ok(all.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    /// Everything, after `hello`.
    State {
        me: Me,
        #[serde(deserialize_with = "readable")]
        friends: Vec<Friend>,
        #[serde(deserialize_with = "readable")]
        items: Vec<Item>,
    },
    Me {
        me: Me,
    },
    /// A friend is new, or changed their name, face or the like. Carries their songs too.
    Friend {
        friend: Friend,
    },
    FriendGone {
        id: String,
    },
    /// A friend came, left, or went idle.
    Presence {
        id: String,
        status: Status,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        note: String,
    },
    Playing {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        now: Option<Song>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last: Option<Song>,
    },
    /// Takes the place of one with the same sender, kind and song, if there is one.
    Item {
        item: Item,
    },
    ItemGone {
        id: String,
    },
    /// The server closes the socket. `reason` is `full`, `signed_out`, `update` or `restart`.
    Bye {
        reason: String,
        #[serde(default)]
        retry_after_s: u64,
    },
    Pong,
    #[serde(other)]
    Unknown,
}

// --- HTTP bodies ----------------------------------------------------------------------------

/// The answer to making a profile, `recover` and `claim`. `key` signs this device in and is shown
/// once; so is `recovery`, which `claim` leaves out.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedIn {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<String>,
    pub me: Me,
}

/// `POST /v1/people` and `PATCH /v1/me`, where what is absent stays.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Profile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The whole face but its `photo`, which only an upload sets. A `cover` or none drops the photo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<Face>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sharing: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    /// Empty takes it away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// What to call this device in the list of devices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Code {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
}

/// The reader's own link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub code: String,
    pub expires_at: i64,
    /// How many more people it works for.
    pub left: u32,
}

/// Who a link is from, for the page and the window that ask before adding.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkOwner {
    pub name: String,
    #[serde(default)]
    pub face: Face,
    /// Their picture itself, base64: whoever asks may have no profile to fetch it with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// The day it was last here, in days since 1970. The server keeps no times.
    pub day: i64,
    /// The one asking.
    #[serde(default)]
    pub this: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Send {
    pub to: Vec<String>,
    pub kind: ItemKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<Track>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite: Option<String>,
}

/// The items a send made, so it can be taken back (`POST /v1/unsend`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Sent {
    pub ids: Vec<String>,
}

/// Somebody blocked: only a name to show and an id to unblock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blocked {
    pub id: String,
    pub name: String,
}

/// Draws nothing, or turns the text around.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{3164}' | '\u{ffa0}'
            | '\u{200b}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
            | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}')
}

/// Marks one letter can carry. The languages that stack them need up to three; a pile of them runs
/// over the lines above and below.
const MARKS: usize = 3;

/// Goes on or under the letter before it, in the scripts such piles are made of.
fn mark(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}' | '\u{483}'..='\u{489}' | '\u{610}'..='\u{61a}'
        | '\u{64b}'..='\u{65f}' | '\u{6d6}'..='\u{6ed}' | '\u{e31}' | '\u{e34}'..='\u{e3a}'
        | '\u{e47}'..='\u{e4e}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}'
        | '\u{20d0}'..='\u{20ff}' | '\u{fe20}'..='\u{fe2f}')
}

/// `text` without the marks past [`MARKS`] on one letter.
fn unpiled(text: &str) -> String {
    let mut run = 0;
    let fits = |c: &char| {
        run = if mark(*c) { run + 1 } else { 0 };
        run <= MARKS
    };
    text.chars().filter(fits).collect()
}

/// Trimmed, with inner runs of spaces made one, or `None` when it is too long or holds something that
/// is [`hidden`] or a pile of [`mark`]s.
fn clean(raw: &str, max: usize) -> Option<String> {
    let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let ok = text.chars().count() <= max && text.len() <= 4 * max;
    (ok && !text.chars().any(hidden) && unpiled(&text) == text).then_some(text)
}

/// A title or an artist as it is passed on: somebody else's words, so what [`clean`] refuses is left
/// out instead, and what is over `max` bytes cut off.
pub fn clean_words(raw: &str, max: usize) -> String {
    let words = raw.split(|c: char| c.is_whitespace() || c.is_control());
    let line = words.filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    let mut text = unpiled(&line.chars().filter(|c| !hidden(*c)).collect::<String>());
    text.truncate(text.floor_char_boundary(max));
    text.trim().to_owned()
}

/// The two joiners pass [`clean`], Persian names and family emoji need them, but not on their own.
fn empty(text: &str) -> bool {
    text.chars().all(|c| matches!(c, '\u{200c}' | '\u{200d}'))
}

/// A name as it is kept, or `None` when it cannot be one.
pub fn clean_name(raw: &str) -> Option<String> {
    clean(raw, NAME_MAX).filter(|n| !empty(n))
}

/// The line next to a status as it is kept. Empty is fine: there is none then.
pub fn clean_note(raw: &str) -> Option<String> {
    clean(raw, NOTE_MAX).map(|n| if empty(&n) { String::new() } else { n })
}

/// Whether `b` is a profile picture as the apps make them: one plain JPEG, small enough that drawing it
/// costs nobody much, with nothing in it but what draws it. No notes of a camera, no second picture,
/// nothing after its end.
pub fn is_photo(b: &[u8]) -> bool {
    if b.len() > PHOTO_MAX_BYTES || !b.starts_with(&[0xff, 0xd8]) {
        return false;
    }
    let (mut i, mut sized) = (2, false);
    while let Some(&[0xff, marker, hi, lo]) = b.get(i..).and_then(|s| s.first_chunk::<4>()) {
        let len = usize::from(u16::from_be_bytes([hi, lo]));
        // Its length counts the two bytes that hold it.
        let Some(part) = b.get(i + 4..i + 2 + len) else { return false };
        i += 2 + len;
        match marker {
            // JFIF, the colours' profile, and the tables.
            0xe0 | 0xe2 | 0xdb | 0xc4 | 0xdd => {}
            // The frame: height and width follow its depth.
            0xc0 if !sized => {
                let Some(d) = part.get(1..5) else { return false };
                let ok =
                    |a, b| (1..=2 * PHOTO_SIDE).contains(&u32::from(u16::from_be_bytes([a, b])));
                if !ok(d[0], d[1]) || !ok(d[2], d[3]) {
                    return false;
                }
                sized = true;
            }
            // The picture itself: up to the first marker in it that is no restart, which is the end.
            0xda if sized => {
                let scan = &b[i..];
                let marked = |w: &[u8]| w[0] == 0xff && !matches!(w[1], 0 | 0xd0..=0xd7);
                let end = scan.windows(2).position(marked);
                return end.is_some_and(|at| scan[at + 1] == 0xd9 && at + 2 == scan.len());
            }
            _ => return false,
        }
    }
    false
}

/// A code as typed or pasted, down to its letters: no spaces, dashes or case, and the letters that
/// look like digits read as them. Codes are made without I, L, O and U.
pub fn clean_code(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_an_older_reader_does_not_know_is_skipped() {
        let m: ServerMessage = serde_json::from_str(r#"{"type":"poke","id":"x"}"#).unwrap();
        assert_eq!(m, ServerMessage::Unknown);
        let m: ClientMessage = serde_json::from_str(r#"{"type":"poke"}"#).unwrap();
        assert_eq!(m, ClientMessage::Unknown);
        let i: Item =
            serde_json::from_str(r#"{"id":"a","from":"b","kind":"playlist","at":1,"x":2}"#)
                .unwrap();
        assert_eq!(i.kind, ItemKind::Unknown);
        let m: ServerMessage = serde_json::from_str(
            r#"{"type":"state","me":{"id":"a","name":"b"},"items":[],
                "friends":[{"id":"x","name":7},{"id":"y","name":"Maya"}]}"#,
        )
        .unwrap();
        let ServerMessage::State { friends, .. } = m else { panic!("{m:?}") };
        assert_eq!(friends.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), ["y"]);
    }

    #[test]
    fn a_face_only_takes_a_cover_from_google() {
        let read = |u: &str| {
            serde_json::from_str::<Face>(&format!(r#"{{"tint":3,"cover":"{u}"}}"#)).unwrap().cover
        };
        assert!(read("https://lh3.googleusercontent.com/a").is_some());
        assert_eq!(read("https://example.com/a.png"), None);
        assert_eq!(read("file:///etc/passwd"), None);
    }

    #[test]
    fn names() {
        assert_eq!(clean_name("  Maya   B "), Some("Maya B".into()));
        assert_eq!(clean_name("مايا"), Some("مايا".into()));
        assert_eq!(clean_name(""), None);
        assert_eq!(clean_name(" \n "), None);
        assert_eq!(clean_name("a\u{202e}b"), None);
        assert_eq!(clean_name("\u{200b}"), None);
        assert_eq!(clean_name("\u{200d}\u{200c}"), None);
        assert!(clean_name("علی\u{200c}رضا").is_some());
        assert_eq!(clean_name(&"x".repeat(25)), None);
        assert_eq!(clean_name(&"名".repeat(24)).map(|n| n.chars().count()), Some(24));
        assert_eq!(clean_name("M\u{300}\u{301}\u{302}\u{303}aya"), None, "a pile of marks");
        assert!(clean_name("Ng\u{75}\u{31b}\u{303}").is_some());
    }

    #[test]
    fn words_of_a_song() {
        assert_eq!(clean_words("  One\nTwo\u{202e} \u{200b}Three ", 400), "One Two Three");
        assert_eq!(clean_words(&"名".repeat(200), 400).chars().count(), 133);
        assert_eq!(clean_words(&format!("a{}", "\u{336}".repeat(9)), 400).chars().count(), 4);
        assert_eq!(clean_words("\u{200b}\n", 400), "");
    }

    /// One part of a JPEG: its marker, its length and what is in it.
    fn part(marker: u8, of: &[u8]) -> Vec<u8> {
        let mut b = vec![0xff, marker];
        b.extend((of.len() as u16 + 2).to_be_bytes());
        b.extend(of);
        b
    }

    fn jpeg(w: u16, h: u16, more: &[u8]) -> Vec<u8> {
        let ([ha, hb], [wa, wb]) = (h.to_be_bytes(), w.to_be_bytes());
        let parts = [
            vec![0xff, 0xd8],
            part(0xe0, b"JFIF"),
            more.to_vec(),
            part(0xc0, &[8, ha, hb, wa, wb, 1]),
            part(0xda, &[1]),
            vec![1, 0xff, 0, 2, 0xff, 0xd0, 3, 0xff, 0xd9],
        ];
        parts.concat()
    }

    #[test]
    fn only_a_small_plain_jpeg_is_a_photo() {
        assert!(is_photo(&jpeg(256, 256, &[])));
        assert!(is_photo(&jpeg(256, 256, &part(0xe2, b"ICC"))));
        assert!(!is_photo(&jpeg(9000, 9000, &[])));
        assert!(!is_photo(&jpeg(0, 256, &[])));
        assert!(!is_photo(&jpeg(256, 256, &part(0xe1, b"Exif"))), "where it was taken");
        assert!(!is_photo(&jpeg(256, 256, &part(0xfe, b"a note"))));
        assert!(!is_photo(&jpeg(256, 256, &part(0xc2, &[8, 1, 0, 1, 0, 1]))), "progressive");
        assert!(!is_photo(b"\x89PNG\r\n\x1a\n"));
        assert!(!is_photo(b"<svg onload=alert(1)>"));
        let whole = jpeg(256, 256, &[]);
        for n in 0..whole.len() {
            assert!(!is_photo(&whole[..n]), "cut at {n}");
        }
        assert!(!is_photo(&[&whole[..], b"PK"].concat()), "something behind it");
        assert!(!is_photo(&[&whole[..], &whole].concat()), "a second one behind it");
        assert!(!is_photo(&jpeg(256, 256, &part(0xe2, &[0; PHOTO_MAX_BYTES]))));
    }

    #[test]
    fn notes() {
        assert_eq!(clean_note("  exam week 😭 "), Some("exam week 😭".into()));
        assert_eq!(clean_note(" "), Some(String::new()));
        assert_eq!(clean_note(&"x".repeat(81)), None);
        assert_eq!(clean_note("a\u{202e}b"), None);
    }

    #[test]
    fn a_status_from_a_newer_app_reads_as_online() {
        assert_eq!(serde_json::from_str::<Status>("\"brb\"").unwrap(), Status::On);
        assert_eq!(serde_json::to_string(&Status::On).unwrap(), "\"on\"");
        let me: Me = serde_json::from_str(r#"{"id":"a","name":"b"}"#).unwrap();
        assert_eq!(me.status, Status::On);
    }

    #[test]
    fn codes_as_people_type_them() {
        assert_eq!(clean_code(" k7qm2-xpt9a "), "K7QM2XPT9A");
        assert_eq!(clean_code("o1il"), "0111");
    }
}
