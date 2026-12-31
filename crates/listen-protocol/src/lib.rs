//! Shared wire types for Limusic "Listen Together". JSON over WebSocket, used by both the sync
//! server (`crates/sync-server`) and the app (`crates/core/src/listentogether`).
//!
//! The design is copied from Metrolist's `metroserver` (see `context/19-listen-together.md`):
//! host-authoritative, push-based sync, server-extrapolated playback position. The differences:
//! JSON instead of protobuf, and the server hands the host role off 20s after a disconnect instead
//! of freezing the room for 15 minutes (context/19 §4.7 "host-gone dead zone").

use serde::{Deserialize, Deserializer, Serialize};

/// A track in the shared room. `id` is a raw YouTube videoId — the client resolves and plays it
/// locally through the normal orchestrator; the server only relays it (context/19 Part B §6).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    /// Anything but a [`google_image`] is read as none.
    #[serde(default, deserialize_with = "read_cover")]
    pub thumbnail: Option<String>,
    /// Track length in ms (0 if unknown). Only used for clamping/UI.
    #[serde(default)]
    pub duration_ms: i64,
    /// Username of the guest who added this track to the shared queue (Spotify-Jam-style adds).
    /// `None` for tracks from the host's own playlist. Stamped by the host client on enqueue
    /// (mirrors Metrolist's `TrackInfo.SuggestedBy`, context/19 §3.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_by: Option<String>,
}

/// Whether `url` is a picture on one of the hosts YouTube's covers are on: `lh3.`, `yt3.` or `i.` before
/// one of three domains. Not every name under them.
/// A cover from someone else is loaded without a click, so any other address would let them make
/// the app fetch what they like, and on Windows a path (`\\host\share`) sends the user's NTLM
/// credentials to that host.
///
/// The host ends at the first slash: no user, port, backslash, query or fragment for a real URL parser
/// to read differently.
pub fn google_image(url: &str) -> bool {
    let Some((host, _)) = url.strip_prefix("https://").and_then(|r| r.split_once('/')) else {
        return false;
    };
    let Some((name, domain)) = host.split_once('.') else { return false };
    let digits = name.trim_start_matches(|c: char| c.is_ascii_lowercase());
    matches!(&name[..name.len() - digits.len()], "lh" | "yt" | "i")
        && digits.bytes().all(|b| b.is_ascii_digit())
        && matches!(domain, "googleusercontent.com" | "ggpht.com" | "ytimg.com")
}

fn read_cover<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.filter(|u| google_image(u)))
}

/// How many colours a face can have; [`Face::tint`] counts below it.
pub const TINTS: u8 = 8;

/// What stands for a person in a room: a cover they picked, or one of the pictures every app ships,
/// or their first letter, the last two on a colour. No picture is ever uploaded, so there is nothing
/// for a server to keep and nothing to moderate past what a song's cover can already show.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Face {
    /// None: [`Face::tint_for`] the name, the same on every screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<u8>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_face_cover"
    )]
    pub cover: Option<String>,
    /// The name of a bundled picture. One the reader doesn't have is drawn as the letter.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "read_pic")]
    pub pic: Option<String>,
}

impl Face {
    /// Nobody picked anything, or their app predates faces. Left out of the JSON.
    fn unset(&self) -> bool {
        *self == Face::default()
    }

    /// Whether a cover can be a face: what [`read_face_cover`] lets through.
    pub fn can_wear(url: &str) -> bool {
        url.len() <= 512 && google_image(url)
    }

    /// The colour of somebody who picked none, by the UTF-8 bytes of their name.
    pub fn tint_for(name: &str) -> u8 {
        (name.bytes().map(u32::from).sum::<u32>() % u32::from(TINTS)) as u8
    }
}

fn read_face_cover<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.filter(|u| Face::can_wear(u)))
}

fn read_pic<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let name = |p: &String| p.len() <= 24 && p.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
    Ok(Option::<String>::deserialize(d)?.filter(name))
}

/// A room participant.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct User {
    pub user_id: String,
    pub username: String,
    pub is_host: bool,
    pub is_connected: bool,
    #[serde(default, skip_serializing_if = "Face::unset")]
    pub face: Face,
}

/// The authoritative shared state the server owns and syncs to everyone.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RoomState {
    pub room_code: String,
    pub host_id: String,
    pub users: Vec<User>,
    pub current_track: Option<Track>,
    pub is_playing: bool,
    pub position_ms: i64,
    /// Server wall-clock ms when `position_ms` was last set. Lets clients extrapolate the live
    /// position (context/19 §6.2).
    pub last_update_ms: i64,
    pub volume: f64,
    pub queue: Vec<Track>,
    /// The host lets guests play, pause, skip, seek and edit the queue (#603). Their controls go
    /// to the host's app as `remote`, which runs them, so the host stays the only clock. Absent
    /// (false) from a server that predates it, which then never forwards them either.
    #[serde(default, skip_serializing_if = "is_false")]
    pub guest_control: bool,
    /// The host's shuffle and repeat, from its last [`Playback`] that carried them.
    #[serde(default, skip_serializing_if = "is_false")]
    pub shuffle: bool,
    /// "off" | "all" | "one"; empty when the host never said.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repeat: String,
}

impl RoomState {
    /// Extrapolated live position at `now_ms`: if playing, last reported position plus elapsed
    /// wall-clock since it was set (context/19 §6.2 `livePlaybackPosition`).
    pub fn live_position_ms(&self, now_ms: i64) -> i64 {
        let mut p = self.position_ms;
        if self.is_playing && self.last_update_ms > 0 {
            let elapsed = now_ms - self.last_update_ms;
            if elapsed > 0 {
                p += elapsed;
            }
        }
        p.max(0)
    }
}

/// A pending track suggestion from a guest, awaiting host approval.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Suggestion {
    pub id: String,
    pub from_user_id: String,
    pub from_username: String,
    pub track: Track,
}

/// What kind of playback action this is. Flat struct (below) mirrors Metrolist's
/// `PlaybackActionPayload` (context/19 §6.3) — one shape carries both the host command and the
/// broadcast, with only the relevant fields populated per kind.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackKind {
    Play,
    Pause,
    Seek,
    ChangeTrack,
    SyncQueue,
    SetVolume,
}

/// The core sync payload. Host → server → all clients. Only the fields relevant to `kind` are set.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Playback {
    pub kind: PlaybackKind,
    #[serde(default)]
    pub position_ms: i64,
    /// Stamped by the server on `Play` rebroadcast so clients can offset for latency (context/19
    /// §6.5). 0 on the client→server request.
    #[serde(default)]
    pub server_time_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<Track>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<Vec<Track>>,
    #[serde(default)]
    pub playing: bool,
    #[serde(default)]
    pub volume: f64,
    /// Listen Together host: its shuffle, on its `change_track` and `sync_queue`, so the guests'
    /// buttons show it (#603). Absent from an older host and on the device link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shuffle: Option<bool>,
    /// The same for repeat: "off" | "all" | "one".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<String>,
}

impl Playback {
    pub fn new(kind: PlaybackKind) -> Self {
        Playback {
            kind,
            position_ms: 0,
            server_time_ms: 0,
            track: None,
            queue: None,
            playing: false,
            volume: 0.0,
            shuffle: None,
            repeat: None,
        }
    }
    pub fn at(kind: PlaybackKind, position_ms: i64) -> Self {
        Playback { position_ms, ..Playback::new(kind) }
    }
}

/// A control for another linked device (device link). Clients send it inside `remote`; the server
/// forwards the JSON without reading it, so a new action needs no server change, and a client
/// ignores an action it doesn't know.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RemoteAction {
    Play,
    Pause,
    Next,
    Previous,
    Seek {
        position_ms: i64,
    },
    /// 0.0..=1.0
    SetVolume {
        volume: f64,
    },
    /// One song, with its radio behind it.
    PlayTrack {
        track: Track,
    },
    /// A list: a playlist, album or radio. `start` is the tapped row, `None` = just play it.
    PlayTracks {
        tracks: Vec<Track>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start: Option<usize>,
        /// Lets autoplay carry on with the list's radio when it runs out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_name: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        shuffle: bool,
    },
    /// The queue row at `index` in the player's whole queue ([`LinkStatus::offset`] + position).
    /// `id` is the row's track: a queue that moved meanwhile is searched for it instead.
    PlayIndex {
        index: usize,
        id: String,
    },
    Remove {
        index: usize,
        id: String,
    },
    /// Drag to reorder: queue indices, as `move_in_queue` takes them.
    Move {
        from: usize,
        to: usize,
    },
    PlayNext {
        tracks: Vec<Track>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
    },
    AddToQueue {
        tracks: Vec<Track>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
    },
    ClearQueued,
    SetShuffle {
        on: bool,
    },
    /// "off" | "all" | "one"
    SetRepeat {
        mode: String,
    },
    /// The player's own Autoplay setting.
    SetAutoplay {
        on: bool,
    },
    /// To a device that isn't playing: play what the player plays, from where it is now, with its
    /// queue (Continue here, asked from another device).
    TakeOver,
}

/// The player's queue, for the other devices' player views (device link). Sent as `link_status`
/// whenever it changes; the server keeps the last one without reading it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct LinkStatus {
    /// The queue around the playing track, in play order.
    pub items: Vec<LinkItem>,
    /// Where `items[0]` is in the whole queue: remote actions name rows by queue index.
    #[serde(default)]
    pub offset: usize,
    /// The playing row, in `items`.
    #[serde(default)]
    pub current: usize,
    #[serde(default)]
    pub shuffle: bool,
    /// Dynamic shuffle, with `shuffle`. Absent (false) from a player that predates it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub dynamic: bool,
    /// "off" | "all" | "one"
    #[serde(default)]
    pub repeat: String,
    /// The playlist or album the queue plays from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The player's Autoplay setting; absent from a player that predates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autoplay: Option<bool>,
}

/// A queue row with the marks the queue panel draws.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LinkItem {
    #[serde(flatten)]
    pub track: Track,
    /// Play next.
    #[serde(default, skip_serializing_if = "is_false")]
    pub queued: bool,
    /// Add to queue.
    #[serde(default, skip_serializing_if = "is_false")]
    pub queued_end: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_from: Option<String>,
    /// Put there by autoplay.
    #[serde(default, skip_serializing_if = "is_false")]
    pub autoplay: bool,
    /// Lined up by dynamic shuffle.
    #[serde(default, skip_serializing_if = "is_false")]
    pub suggested: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Client → server. Internally tagged on `type`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    /// Create a room and become host.
    CreateRoom {
        username: String,
        #[serde(default, skip_serializing_if = "Face::unset")]
        face: Face,
    },
    /// Request to join an existing room (host must approve).
    JoinRoom {
        room_code: String,
        username: String,
        #[serde(default, skip_serializing_if = "Face::unset")]
        face: Face,
    },
    /// Re-attach after a dropped socket, using the token from create/join.
    Reconnect {
        session_token: String,
    },
    /// Leave the current room.
    LeaveRoom,
    /// Host: approve/reject a pending joiner.
    ApproveJoin {
        user_id: String,
    },
    RejectJoin {
        user_id: String,
    },
    /// Host: remove a participant.
    KickUser {
        user_id: String,
    },
    /// Host: hand the host role to another participant.
    TransferHost {
        user_id: String,
    },
    /// Host: a playback action to broadcast to everyone.
    Playback(Playback),
    /// Guest: suggest a track to the host.
    Suggest {
        track: Track,
    },
    /// Host: act on a suggestion.
    ApproveSuggestion {
        id: String,
    },
    RejectSuggestion {
        id: String,
    },
    /// Pull the current authoritative state (drift correction / after reconnect).
    RequestSync,
    /// Keepalive.
    Ping,
    /// Device link: join (or create) the link room keyed by `secret`. Holding the secret is
    /// membership, so there is no approval step.
    JoinLink {
        secret: String,
        device_id: String,
        name: String,
    },
    /// Device link member: ask for a 6-letter pairing code for this room.
    PairStart,
    /// A device not in any room trades a pairing code for the link secret.
    PairClaim {
        code: String,
    },
    /// Device link: a control for another device, the player unless `to` names one. `action` is
    /// a [`RemoteAction`]; the server forwards it unread. Listen Together: a guest's control for
    /// the host (`to` unused), forwarded only while the room has `guest_control`.
    Remote {
        action: serde_json::Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<String>,
    },
    /// Device link, from the player: its queue as a [`LinkStatus`], kept and passed on unread.
    LinkStatus {
        status: serde_json::Value,
    },
    /// Listen Together host: let guests control playback, or stop. The server drops it on a host
    /// change, so each host sets it again by their own choice.
    SetGuestControl {
        on: bool,
    },
    /// Listen Together: a new face while in the room.
    SetFace {
        face: Face,
    },
}

/// Server → client. Internally tagged on `type`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    RoomCreated {
        room_code: String,
        user_id: String,
        session_token: String,
        state: RoomState,
    },
    /// Host receives this when someone requests to join.
    JoinRequest {
        user_id: String,
        username: String,
        #[serde(default, skip_serializing_if = "Face::unset")]
        face: Face,
    },
    JoinApproved {
        user_id: String,
        session_token: String,
        state: RoomState,
    },
    JoinRejected {
        reason: String,
    },
    Reconnected {
        user_id: String,
        is_host: bool,
        state: RoomState,
    },
    UserJoined {
        user: User,
    },
    UserLeft {
        user_id: String,
    },
    UserDisconnected {
        user_id: String,
    },
    UserReconnected {
        user_id: String,
    },
    HostChanged {
        host_id: String,
    },
    /// A playback action to apply (guests) / echo (host).
    SyncPlayback(Playback),
    /// Full state, in reply to `RequestSync`.
    SyncState {
        state: RoomState,
    },
    SuggestionReceived {
        suggestion: Suggestion,
    },
    SuggestionApproved {
        id: String,
    },
    SuggestionRejected {
        id: String,
        reason: String,
    },
    Kicked {
        reason: String,
    },
    Error {
        code: String,
        message: String,
    },
    /// The server's time as it answered, for a room to be heard in step. An older server doesn't say.
    Pong {
        #[serde(default)]
        server_time_ms: i64,
    },
    /// Device link: reply to `JoinLink`. `room_code` is empty so the secret is never echoed.
    /// `status` is the player's last `link_status`.
    LinkJoined {
        state: RoomState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<serde_json::Value>,
    },
    PairCode {
        code: String,
        expires_in_s: u32,
    },
    Paired {
        secret: String,
    },
    /// Device link: a control forwarded from another device. `from` is the sender's device id.
    Remote {
        from: String,
        action: serde_json::Value,
    },
    /// Device link: the player's queue changed.
    LinkStatus {
        status: serde_json::Value,
    },
    /// Listen Together, to the guests: the host turned guest control on or off. A host change
    /// turns it off without this message.
    GuestControl {
        on: bool,
    },
    /// Listen Together, to everyone else: somebody changed their face.
    UserFace {
        user_id: String,
        face: Face,
    },
}

impl ClientMessage {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("serialize ClientMessage")
    }
}

impl ServerMessage {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("serialize ServerMessage")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_roundtrips_flat() {
        let p = Playback {
            kind: PlaybackKind::ChangeTrack,
            position_ms: 4200,
            server_time_ms: 0,
            track: Some(Track {
                id: "dQw4w9WgXcQ".into(),
                title: "x".into(),
                artist: "y".into(),
                thumbnail: None,
                duration_ms: 180_000,
                queued_by: None,
            }),
            queue: Some(vec![]),
            playing: true,
            volume: 0.0,
            shuffle: None,
            repeat: None,
        };
        let msg = ClientMessage::Playback(p);
        let json = msg.to_json();
        // Internally-tagged newtype variant flattens the struct fields alongside the tag.
        assert!(json.contains("\"type\":\"playback\""));
        assert!(json.contains("\"kind\":\"change_track\""));
        let back: ClientMessage = serde_json::from_str(&json).unwrap();
        match back {
            ClientMessage::Playback(p) => {
                assert_eq!(p.kind, PlaybackKind::ChangeTrack);
                assert_eq!(p.position_ms, 4200);
                assert_eq!(p.track.unwrap().id, "dQw4w9WgXcQ");
            }
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn only_google_covers_are_read() {
        for url in [
            "https://lh3.googleusercontent.com/abc=w544-h544-l90-rj",
            "https://yt3.ggpht.com/a",
            "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg?sqp=a&rs=b",
            "https://i9.ytimg.com/a",
        ] {
            assert!(google_image(url), "{url}");
        }
        for url in [
            "",
            r"\\evil\share\a.jpg",
            "/home/me/a.jpg",
            "file://evil/share/a.jpg",
            "http://i.ytimg.com/a.jpg",
            "https://192.168.1.1/reboot",
            "https://evilytimg.com/a",
            "https://ytimg.com.evil.com/a",
            "https://i.ytimg.com@evil.com/a",
            "https://evil.com#.ytimg.com/a",
            "https://evil.com?.ytimg.com/a",
            r"https://evil.com\.ytimg.com/a",
            "https://i.ytimg.com:8080/a",
            "https://evil.com/.ytimg.com/a",
            "https://ytimg.com/a",
            "https://a.i.ytimg.com/a",
            "https://other.googleusercontent.com/a",
            "https://lh3x.googleusercontent.com/a",
            "https://9.googleusercontent.com/a",
            "https://s2.googleusercontent.com/s2/favicons?domain=evil.com",
        ] {
            assert!(!google_image(url), "{url}");
        }

        // Every track that arrives, wherever it sits in a message.
        let track =
            r#"{"id":"dQw4w9WgXcQ","title":"t","artist":"a","thumbnail":"\\\\evil\\s\\a.jpg"}"#;
        let json = format!(
            r#"{{"type":"sync_playback","kind":"change_track","track":{track},"queue":[{track}]}}"#
        );
        let Ok(ServerMessage::SyncPlayback(p)) = serde_json::from_str(&json) else { panic!() };
        assert_eq!(p.track.unwrap().thumbnail, None);
        assert_eq!(p.queue.unwrap()[0].thumbnail, None);
        let item: LinkItem = serde_json::from_str(track).unwrap();
        assert_eq!(item.track.thumbnail, None);
        let kept = track.replace(r"\\\\evil\\s\\a.jpg", "https://i.ytimg.com/a.jpg");
        let kept: Track = serde_json::from_str(&kept).unwrap();
        assert_eq!(kept.thumbnail.as_deref(), Some("https://i.ytimg.com/a.jpg"));
    }

    #[test]
    fn unit_variant_roundtrips() {
        let json = ClientMessage::LeaveRoom.to_json();
        assert_eq!(json, "{\"type\":\"leave_room\"}");
        assert!(matches!(
            serde_json::from_str::<ClientMessage>(&json).unwrap(),
            ClientMessage::LeaveRoom
        ));
    }

    #[test]
    fn live_position_extrapolates_only_while_playing() {
        let mut s = RoomState { position_ms: 1000, last_update_ms: 10_000, ..Default::default() };
        // Paused: no extrapolation.
        assert_eq!(s.live_position_ms(15_000), 1000);
        // Playing: + elapsed wall clock.
        s.is_playing = true;
        assert_eq!(s.live_position_ms(15_000), 6000);
        // Never negative.
        assert_eq!(s.live_position_ms(5_000), 1000);
    }

    /// Guest control (#603) on the wire; Android's codec needs the same lines.
    #[test]
    fn guest_control_lines() {
        client_line(
            r#"{"type":"set_guest_control","on":true}"#,
            ClientMessage::SetGuestControl { on: true },
        );
        server_line(
            r#"{"type":"guest_control","on":false}"#,
            ServerMessage::GuestControl { on: false },
        );
        let mut p = Playback::new(PlaybackKind::SyncQueue);
        p.queue = Some(vec![]);
        p.shuffle = Some(true);
        p.repeat = Some("one".into());
        server_line(
            r#"{"type":"sync_playback","kind":"sync_queue","position_ms":0,"server_time_ms":0,"queue":[],"playing":false,"volume":0.0,"shuffle":true,"repeat":"one"}"#,
            ServerMessage::SyncPlayback(p),
        );
        // Off stays out of the room state, so the bytes an old client reads don't change.
        assert!(!serde_json::to_string(&RoomState::default()).unwrap().contains("guest_control"));
        let on = RoomState { guest_control: true, ..Default::default() };
        let json = serde_json::to_string(&on).unwrap();
        assert!(json.ends_with(r#""guest_control":true}"#));
        assert!(serde_json::from_str::<RoomState>(&json).unwrap().guest_control);
    }

    /// Faces on the wire. One nobody picked stays out of it, so an old app reads the bytes it did.
    #[test]
    fn face_lines() {
        client_line(
            r#"{"type":"create_room","username":"a"}"#,
            ClientMessage::CreateRoom { username: "a".into(), face: Face::default() },
        );
        let fox = Face { tint: Some(3), pic: Some("fox".into()), ..Default::default() };
        client_line(
            r#"{"type":"join_room","room_code":"X","username":"a","face":{"tint":3,"pic":"fox"}}"#,
            ClientMessage::JoinRoom {
                room_code: "X".into(),
                username: "a".into(),
                face: fox.clone(),
            },
        );
        client_line(
            r#"{"type":"set_face","face":{"tint":3,"pic":"fox"}}"#,
            ClientMessage::SetFace { face: fox.clone() },
        );
        server_line(
            r#"{"type":"user_face","user_id":"u","face":{"tint":3,"pic":"fox"}}"#,
            ServerMessage::UserFace { user_id: "u".into(), face: fox },
        );
        // Both are read as none when they are not what an app sends: neither reaches a path or a host.
        for bad in [
            r#"{"pic":"../../etc/passwd"}"#,
            r#"{"pic":"aaaaaaaaaaaaaaaaaaaaaaaaa"}"#,
            r#"{"cover":"https://evil.com/a.jpg"}"#,
        ] {
            assert_eq!(serde_json::from_str::<Face>(bad).unwrap(), Face::default(), "{bad}");
        }
    }

    /// The device-link wire lines, byte for byte. Android's `MessageCodecTest` holds the same
    /// strings, so a drift fails on both sides.
    const SECRET: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ";
    const DEVICE: &str = "0b6e1f9a-3c2d-4e5f-8a7b-9c0d1e2f3a4b";

    fn client_line(json: &str, msg: ClientMessage) {
        assert_eq!(msg.to_json(), json);
        assert_eq!(serde_json::from_str::<ClientMessage>(json).unwrap().to_json(), json);
    }

    fn server_line(json: &str, msg: ServerMessage) {
        assert_eq!(msg.to_json(), json);
        assert_eq!(serde_json::from_str::<ServerMessage>(json).unwrap().to_json(), json);
    }

    #[test]
    fn device_link_lines() {
        assert_eq!(SECRET.len(), 43);
        client_line(
            &format!(
                r#"{{"type":"join_link","secret":"{SECRET}","device_id":"{DEVICE}","name":"fedora"}}"#
            ),
            ClientMessage::JoinLink {
                secret: SECRET.into(),
                device_id: DEVICE.into(),
                name: "fedora".into(),
            },
        );
        server_line(
            &format!(
                r#"{{"type":"link_joined","state":{{"room_code":"","host_id":"","users":[{{"user_id":"{DEVICE}","username":"fedora","is_host":false,"is_connected":true}}],"current_track":null,"is_playing":false,"position_ms":0,"last_update_ms":0,"volume":1.0,"queue":[]}}}}"#
            ),
            ServerMessage::LinkJoined {
                state: RoomState {
                    users: vec![User {
                        user_id: DEVICE.into(),
                        username: "fedora".into(),
                        is_host: false,
                        is_connected: true,
                        face: Face::default(),
                    }],
                    volume: 1.0,
                    ..Default::default()
                },
                status: None,
            },
        );
        client_line(r#"{"type":"pair_start"}"#, ClientMessage::PairStart);
        server_line(
            r#"{"type":"pair_code","code":"K7QX2M","expires_in_s":120}"#,
            ServerMessage::PairCode { code: "K7QX2M".into(), expires_in_s: 120 },
        );
        client_line(
            r#"{"type":"pair_claim","code":"K7QX2M"}"#,
            ClientMessage::PairClaim { code: "K7QX2M".into() },
        );
        server_line(
            &format!(r#"{{"type":"paired","secret":"{SECRET}"}}"#),
            ServerMessage::Paired { secret: SECRET.into() },
        );
        client_line(
            r#"{"type":"remote","action":{"kind":"seek","position_ms":61000}}"#,
            ClientMessage::Remote {
                action: serde_json::json!({"kind": "seek", "position_ms": 61000}),
                to: None,
            },
        );
        client_line(
            &format!(r#"{{"type":"remote","action":{{"kind":"take_over"}},"to":"{DEVICE}"}}"#),
            ClientMessage::Remote {
                action: serde_json::json!({"kind": "take_over"}),
                to: Some(DEVICE.into()),
            },
        );
        server_line(
            &format!(r#"{{"type":"remote","from":"{DEVICE}","action":{{"kind":"next"}}}}"#),
            ServerMessage::Remote {
                from: DEVICE.into(),
                action: serde_json::json!({"kind": "next"}),
            },
        );
        client_line(
            r#"{"type":"link_status","status":{"current":0,"items":[],"offset":0}}"#,
            ClientMessage::LinkStatus {
                status: serde_json::json!({"current": 0, "items": [], "offset": 0}),
            },
        );
        server_line(
            r#"{"type":"link_status","status":{"current":0,"items":[],"offset":0}}"#,
            ServerMessage::LinkStatus {
                status: serde_json::json!({"current": 0, "items": [], "offset": 0}),
            },
        );
    }

    fn track() -> Track {
        Track {
            id: "dQw4w9WgXcQ".into(),
            title: "x".into(),
            artist: "y".into(),
            thumbnail: None,
            duration_ms: 0,
            queued_by: None,
        }
    }

    #[test]
    fn remote_actions_roundtrip() {
        for a in [
            RemoteAction::Play,
            RemoteAction::Pause,
            RemoteAction::Next,
            RemoteAction::Previous,
            RemoteAction::Seek { position_ms: 5 },
            RemoteAction::SetVolume { volume: 0.5 },
            RemoteAction::PlayTrack { track: track() },
            RemoteAction::PlayTracks {
                tracks: vec![track(), track()],
                start: Some(1),
                source_id: Some("PL1".into()),
                source_name: Some("Mix".into()),
                shuffle: true,
            },
            RemoteAction::PlayIndex { index: 3, id: "a".into() },
            RemoteAction::Remove { index: 4, id: "b".into() },
            RemoteAction::Move { from: 5, to: 2 },
            RemoteAction::PlayNext { tracks: vec![track()], from: Some("Album".into()) },
            RemoteAction::AddToQueue { tracks: vec![track()], from: None },
            RemoteAction::ClearQueued,
            RemoteAction::SetShuffle { on: true },
            RemoteAction::SetRepeat { mode: "one".into() },
            RemoteAction::SetAutoplay { on: false },
            RemoteAction::TakeOver,
        ] {
            // Through the wire message the way a client sends it and the server passes it on.
            let json =
                ClientMessage::Remote { action: serde_json::to_value(&a).unwrap(), to: None }
                    .to_json();
            match serde_json::from_str::<ClientMessage>(&json).unwrap() {
                ClientMessage::Remote { action, .. } => {
                    assert_eq!(serde_json::from_value::<RemoteAction>(action).unwrap(), a, "{json}")
                }
                m => panic!("wrong variant {m:?}"),
            }
        }
        // Android writes these by hand: the shapes, field for field.
        assert_eq!(
            serde_json::to_string(&RemoteAction::SetVolume { volume: 0.5 }).unwrap(),
            r#"{"kind":"set_volume","volume":0.5}"#
        );
        assert_eq!(
            serde_json::to_string(&RemoteAction::PlayIndex { index: 3, id: "a".into() }).unwrap(),
            r#"{"kind":"play_index","index":3,"id":"a"}"#
        );
        assert_eq!(
            serde_json::to_string(&RemoteAction::SetShuffle { on: false }).unwrap(),
            r#"{"kind":"set_shuffle","on":false}"#
        );
        // A newer client's action: an error to skip, not a crash.
        assert!(serde_json::from_value::<RemoteAction>(serde_json::json!({"kind": "teleport"}))
            .is_err());
    }

    #[test]
    fn link_status_roundtrips() {
        let s = LinkStatus {
            items: vec![
                LinkItem {
                    track: track(),
                    queued: false,
                    queued_end: false,
                    queued_from: None,
                    autoplay: false,
                    suggested: false,
                },
                LinkItem {
                    track: track(),
                    queued: true,
                    queued_end: false,
                    queued_from: Some("Album".into()),
                    autoplay: true,
                    suggested: false,
                },
            ],
            offset: 2,
            current: 1,
            shuffle: true,
            dynamic: false,
            repeat: "all".into(),
            source: Some("Mix".into()),
            autoplay: Some(true),
        };
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<LinkStatus>(&json).unwrap(), s);
        // Unset marks stay off the wire.
        assert_eq!(
            serde_json::to_string(&s.items[0]).unwrap(),
            r#"{"id":"dQw4w9WgXcQ","title":"x","artist":"y","thumbnail":null,"duration_ms":0}"#
        );
        assert!(!json.contains("dynamic"));
    }

    /// A dynamic shuffle queue, byte for byte as Android's `MessageCodecTest.linkStatusLines`
    /// writes it.
    #[test]
    fn link_status_dynamic_shuffle_line() {
        let row = |id: &str, title: &str, artist: &str, thumb: &str| Track {
            id: id.into(),
            title: title.into(),
            artist: artist.into(),
            thumbnail: Some(format!("https://i.ytimg.com/{thumb}")),
            duration_ms: 0,
            queued_by: None,
        };
        let plain = |track| LinkItem {
            track,
            queued: false,
            queued_end: false,
            queued_from: None,
            autoplay: false,
            suggested: false,
        };
        let s = LinkStatus {
            items: vec![
                plain(row("dQw4w9WgXcQ", "x", "y", "t")),
                LinkItem {
                    queued: true,
                    queued_from: Some("Album".into()),
                    autoplay: true,
                    ..plain(row("a-B_c123456", "z", "w", "u"))
                },
                LinkItem { suggested: true, ..plain(row("s0", "s", "v", "r")) },
            ],
            offset: 2,
            current: 1,
            shuffle: true,
            dynamic: true,
            repeat: "all".into(),
            source: Some("Mix".into()),
            autoplay: Some(true),
        };
        let line = concat!(
            r#"{"items":[{"id":"dQw4w9WgXcQ","title":"x","artist":"y","thumbnail":"https://i.ytimg.com/t","duration_ms":0},"#,
            r#"{"id":"a-B_c123456","title":"z","artist":"w","thumbnail":"https://i.ytimg.com/u","duration_ms":0,"queued":true,"queued_from":"Album","autoplay":true},"#,
            r#"{"id":"s0","title":"s","artist":"v","thumbnail":"https://i.ytimg.com/r","duration_ms":0,"suggested":true}],"#,
            r#""offset":2,"current":1,"shuffle":true,"dynamic":true,"repeat":"all","source":"Mix","autoplay":true}"#,
        );
        assert_eq!(serde_json::to_string(&s).unwrap(), line);
        assert_eq!(serde_json::from_str::<LinkStatus>(line).unwrap(), s);
        // A player from before dynamic shuffle sends neither: plain rows, plain shuffle.
        let old: LinkStatus = serde_json::from_str(
            r#"{"items":[{"id":"a","title":"t","artist":"a"}],"shuffle":true}"#,
        )
        .unwrap();
        assert!(old.shuffle && !old.dynamic && !old.items[0].suggested);
    }

    /// Apps before the pong said the time know it as a word of its own, and an older server sends it
    /// that way.
    #[test]
    fn a_pong_with_the_time_reads_on_both_sides() {
        #[derive(Deserialize, Debug, PartialEq)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum Old {
            Pong,
        }
        let line = serde_json::to_string(&ServerMessage::Pong { server_time_ms: 7 }).unwrap();
        assert_eq!(serde_json::from_str::<Old>(&line).unwrap(), Old::Pong);
        let old = serde_json::from_str(r#"{"type":"pong"}"#).unwrap();
        assert!(matches!(old, ServerMessage::Pong { server_time_ms: 0 }));
    }
}
