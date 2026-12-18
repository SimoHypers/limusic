//! Playlist files (M3U8): a playlist on this machine written out, for another player or another
//! computer, and a playlist file read back in as a new playlist on this machine. Nothing here
//! touches the network: a YouTube entry is kept by its video id, a file on this disk by its path.
//!
//! Every entry carries `#EXTINF` (length, "Artists - Title") so any player can list it, and a
//! YouTube entry also a `#EXTLIMUSIC:` line holding its row, so another Limusic gets the cover,
//! album and artist links back exactly. Players skip `#` lines they do not know.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use innertube::SongItem;

use crate::db::{now_secs, Db};
use crate::local;
use crate::pages::{db_err, local_key, GONE};
use crate::state::LOCAL_PLAYLIST_PREFIX;

const ROW: &str = "#EXTLIMUSIC:";
const TITLE: &str = "#PLAYLIST:";
const INF: &str = "#EXTINF:";
/// A playlist file is text: past this it is not one (or not one worth reading into memory).
const MAX_BYTES: u64 = 16 * 1024 * 1024;

/// An import found nothing that plays here: no YouTube link, and no file the Local tab knows.
pub const EMPTY: &str = "playlist_file_empty";
/// The file is too big to be a playlist.
pub const TOO_BIG: &str = "playlist_file_too_big";

/// What an import made.
#[derive(Debug, Clone, PartialEq)]
pub struct Imported {
    /// The new playlist's browse id (`LOCALPLAYLIST:<n>`).
    pub id: String,
    pub title: String,
    pub added: usize,
    /// Entries that point at nothing playable here: a file not in the Local tab's folders, a link
    /// that is not a YouTube video.
    pub missing: usize,
}

/// What [`read`] took from a file.
#[derive(Debug, Default, PartialEq)]
pub struct Parsed {
    pub title: Option<String>,
    pub songs: Vec<SongItem>,
    pub missing: usize,
}

/// The file for one playlist. A path holding a line break cannot be written as an entry and is
/// left out (no real music folder has one).
pub fn write(title: &str, songs: &[SongItem]) -> String {
    let mut out = format!("#EXTM3U\n{TITLE}{}\n", one_line(title));
    for s in songs {
        let entry = match local::song_path(&s.video_id) {
            Some(path) if path.contains(['\n', '\r']) => continue,
            Some(path) => path.to_owned(),
            None => format!("https://music.youtube.com/watch?v={}", s.video_id),
        };
        let secs = s.duration.as_deref().and_then(secs_of).and_then(|n| i64::try_from(n).ok());
        let secs = secs.unwrap_or(-1);
        let name = match one_line(&s.artists) {
            a if a.is_empty() => one_line(&s.title),
            a => format!("{a} - {}", one_line(&s.title)),
        };
        out += &format!("{INF}{secs},{name}\n");
        if !local::is_local_song(&s.video_id) {
            if let Ok(json) = serde_json::to_string(&kept(s)) {
                out += &format!("{ROW}{json}\n");
            }
        }
        out += &entry;
        out.push('\n');
    }
    out
}

/// Read a playlist file. `dir` is the file's folder, for entries written relative to it; `local`
/// maps a path to its song from the last scan of the Local tab's folders: a file plays here only
/// when the scan knows it, so its title and cover are ours, never the file's word for them.
pub fn read(text: &str, dir: Option<&Path>, local: &HashMap<PathBuf, SongItem>) -> Parsed {
    let mut out = Parsed::default();
    let (mut inf, mut row): (Option<(Option<u64>, String)>, Option<SongItem>) = (None, None);
    for raw in text.trim_start_matches('\u{feff}').lines() {
        let line = raw.trim();
        if let Some(t) = line.strip_prefix(TITLE) {
            out.title = Some(t.trim().to_owned()).filter(|t| !t.is_empty());
        } else if let Some(rest) = line.strip_prefix(INF) {
            // `#EXTINF:<seconds>[ attributes],<name>`: the name is everything after the first
            // comma, commas and all.
            let (head, name) = rest.split_once(',').unwrap_or((rest, ""));
            let secs = head.split_whitespace().next().and_then(|s| s.parse::<i64>().ok());
            inf = Some((secs.and_then(|s| u64::try_from(s).ok()), name.trim().to_owned()));
        } else if let Some(json) = line.strip_prefix(ROW) {
            row = serde_json::from_str(json).ok();
        } else if line.is_empty() || line.starts_with('#') {
            continue;
        } else {
            let (inf, row) = (inf.take(), row.take());
            // The line as written: a file's name may end in a space.
            match entry(raw, dir, local, inf, row) {
                Some(song) => out.songs.push(song),
                None => out.missing += 1,
            }
        }
    }
    out
}

/// One entry: a YouTube video, else a file the scan knows.
fn entry(
    line: &str,
    dir: Option<&Path>,
    local: &HashMap<PathBuf, SongItem>,
    inf: Option<(Option<u64>, String)>,
    row: Option<SongItem>,
) -> Option<SongItem> {
    if let Some(link) = crate::ytlink::parse(line) {
        if link.kind != "song" || !video_id(&link.id) {
            return None;
        }
        // The row is taken only for the video the entry names: the link is what plays, and a
        // row edited to name another would show one song and play a different one.
        if let Some(r) = row.filter(|r| r.video_id == link.id) {
            return Some(kept(&r));
        }
        let (secs, name) = inf.unwrap_or_default();
        let (artists, title) = match name.split_once(" - ") {
            Some((a, t)) => (a.trim().to_owned(), t.trim().to_owned()),
            None => (String::new(), name),
        };
        return Some(SongItem {
            title: if title.is_empty() { link.id.clone() } else { title },
            artists,
            duration: secs.filter(|&s| s > 0).map(fmt_secs),
            // A video's own frame: the one picture of it there is without asking YouTube.
            thumbnail: Some(format!("https://i.ytimg.com/vi/{}/mqdefault.jpg", link.id)),
            video_id: link.id,
            ..Default::default()
        });
    }
    file_entry(line, dir, local).or_else(|| file_entry(line.trim(), dir, local))
}

/// A file the scan knows, by its path or `file://` URL, relative to `dir` when it is.
fn file_entry(
    line: &str,
    dir: Option<&Path>,
    local: &HashMap<PathBuf, SongItem>,
) -> Option<SongItem> {
    let path = match line.strip_prefix("file://") {
        // `file:///C:/x` on Windows: the slash before the drive letter is the URL's, not the path's.
        Some(url) => {
            let url = urlencoding::decode(url).ok()?.into_owned();
            match url.strip_prefix('/').filter(|u| u.get(1..3) == Some(":/")) {
                Some(drive) => drive.to_owned(),
                None => url,
            }
        }
        None => line.to_owned(),
    };
    let joined = match dir {
        Some(dir) if Path::new(&path).is_relative() => dir.join(&path),
        _ => Path::new(&path).to_path_buf(),
    };
    // Paths compare by component, so `C:/x` finds the scan's `C:\x` on Windows.
    let found = |p: &Path| local.get(p).cloned();
    found(&joined).or_else(|| found(&std::fs::canonicalize(&joined).ok()?))
}

/// The row as it travels: what the song is, never where it was (its place in this playlist, a
/// queue's marks, the account's rating and library tokens, a collaborator's face). A picture is
/// kept only from Google's image hosts, so a file passed around cannot make the app fetch from
/// anywhere else.
fn kept(s: &SongItem) -> SongItem {
    let picture = |u: &Option<String>| u.clone().filter(|u| google_image(u));
    SongItem {
        video_id: s.video_id.clone(),
        title: s.title.clone(),
        artists: s.artists.clone(),
        artist_id: s.artist_id.clone(),
        artist_runs: s.artist_runs.clone(),
        album: s.album.clone(),
        album_id: s.album_id.clone(),
        year: s.year.clone(),
        duration: s.duration.clone(),
        thumbnail: picture(&s.thumbnail),
        is_video: s.is_video,
        is_episode: s.is_episode,
        is_upload: s.is_upload,
        explicit: s.explicit,
        counterpart: s.counterpart.clone().filter(|c| video_id(c)),
        counterpart_thumbnail: picture(&s.counterpart_thumbnail),
        counterpart_segments: s.counterpart_segments.clone(),
        ..Default::default()
    }
}

fn google_image(url: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(url) else { return false };
    let host = u.host_str().unwrap_or("");
    u.scheme() == "https"
        && ["googleusercontent.com", "ggpht.com", "ytimg.com"]
            .iter()
            .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

/// A YouTube video id: eleven of `A-Z a-z 0-9 - _`.
fn video_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn one_line(s: &str) -> String {
    s.split(['\n', '\r']).map(str::trim).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ")
}

/// "3:45" or "1:02:03" in seconds.
fn secs_of(d: &str) -> Option<u64> {
    d.trim().split(':').try_fold(0u64, |acc, p| acc.checked_mul(60)?.checked_add(p.parse().ok()?))
}

fn fmt_secs(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Write the playlist on this machine `playlist_id` to `path`, in its own order.
pub fn export(db: &Db, playlist_id: &str, path: &Path) -> Result<(), String> {
    let key = local_key(playlist_id)?;
    let p = db.local_playlist(key).ok_or(GONE)?;
    let songs: Vec<SongItem> = db
        .local_playlist_tracks(key)
        .into_iter()
        .filter_map(|(_, json, _)| serde_json::from_str(&json).ok())
        .collect();
    std::fs::write(path, write(&p.title, &songs)).map_err(|e| e.to_string())
}

/// Make a playlist on this machine from the file at `path`, named as the file names itself, else
/// after the file. Blocking (disk): call it off the UI thread.
pub fn import(db: &Db, path: &Path) -> Result<Imported, String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > MAX_BYTES {
        return Err(TOO_BIG.into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let local: HashMap<PathBuf, SongItem> =
        db.local_tracks(None).iter().map(|t| (PathBuf::from(&t.path), local::to_song(t))).collect();
    let parsed = read(&String::from_utf8_lossy(&bytes), path.parent(), &local);
    if parsed.songs.is_empty() {
        return Err(EMPTY.into());
    }
    let title = parsed
        .title
        .or_else(|| path.file_stem().map(|s| s.to_string_lossy().trim().to_owned()))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "Playlist".into());
    // Every song `read` hands back is already only what a playlist row keeps.
    let rows = parsed
        .songs
        .iter()
        .map(|s| serde_json::to_string(s).map(|json| (s.video_id.clone(), json)))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let key = db.create_local_playlist(&title, now_secs()).map_err(db_err)?;
    match db.add_local_playlist_tracks(key, &rows, now_secs()) {
        Ok(went) => Ok(Imported {
            id: format!("{LOCAL_PLAYLIST_PREFIX}{key}"),
            title,
            added: went.iter().filter(|w| **w).count(),
            missing: parsed.missing,
        }),
        Err(e) => {
            // No empty playlist left behind by a write that failed.
            let _ = db.delete_local_playlist(key);
            Err(db_err(e))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str, title: &str, artists: &str, duration: &str) -> SongItem {
        SongItem {
            video_id: id.into(),
            title: title.into(),
            artists: artists.into(),
            duration: Some(duration.into()),
            thumbnail: Some("https://lh3.googleusercontent.com/abc=w120".into()),
            album: Some("Album".into()),
            set_video_id: Some("7".into()),
            added_at: Some(5),
            queued: true,
            ..Default::default()
        }
    }

    #[test]
    fn a_playlist_goes_out_to_a_file_and_comes_back_as_a_new_one() {
        let db = Db::open(Path::new(":memory:")).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let key = db.create_local_playlist("Late", 1).unwrap();
        let rows: Vec<(String, String)> =
            [song("dQw4w9WgXcQ", "A", "X", "3:00"), song("FGBhQbmPwH8", "B", "Y", "4:00")]
                .iter()
                .map(|s| (s.video_id.clone(), serde_json::to_string(&kept(s)).unwrap()))
                .collect();
        db.add_local_playlist_tracks(key, &rows, 2).unwrap();
        let file = dir.path().join("late.m3u8");
        export(&db, &format!("{LOCAL_PLAYLIST_PREFIX}{key}"), &file).unwrap();
        let got = import(&db, &file).unwrap();
        assert_eq!((got.title.as_str(), got.added, got.missing), ("Late", 2, 0));
        let new = local_key(&got.id).unwrap();
        assert_ne!(new, key, "a new playlist, the old one left alone");
        let json = |k| db.local_playlist_tracks(k).into_iter().map(|r| r.1).collect::<Vec<_>>();
        assert_eq!(json(new), json(key));
        // Nothing that plays here makes no playlist at all.
        let empty = dir.path().join("empty.m3u");
        std::fs::write(&empty, "#EXTM3U\n/nowhere/x.mp3\n").unwrap();
        assert_eq!(import(&db, &empty), Err(EMPTY.into()));
        assert_eq!(db.local_playlists().len(), 2);
    }

    #[test]
    fn a_written_playlist_reads_back_the_same() {
        let file_song = SongItem {
            video_id: format!("{}/music/a b.flac", local::SONG_PREFIX),
            title: "Here".into(),
            artists: "Me".into(),
            duration: Some("1:02:03".into()),
            ..Default::default()
        };
        let songs = vec![song("dQw4w9WgXcQ", "Up, Down", "Rick", "3:33"), file_song.clone()];
        let text = write("Road\ntrip", &songs);
        assert!(text.starts_with("#EXTM3U\n#PLAYLIST:Road trip\n#EXTINF:213,Rick - Up, Down\n"));
        assert!(text.contains("\n#EXTINF:3723,Me - Here\n/music/a b.flac\n"));
        let local = HashMap::from([(PathBuf::from("/music/a b.flac"), file_song.clone())]);
        let back = read(&text, None, &local);
        assert_eq!(back.title.as_deref(), Some("Road trip"));
        assert_eq!(back.missing, 0);
        // The row travels as the song: never its place here or a queue's marks.
        let want =
            SongItem { set_video_id: None, added_at: None, queued: false, ..songs[0].clone() };
        assert_eq!(back.songs, vec![want, file_song]);
    }

    #[test]
    fn another_players_file_reads_by_its_links_and_names() {
        let text = "\u{feff}#EXTM3U\r\n#EXTINF:200,Daft Punk - One More Time\r\nhttps://youtu.be/FGBhQbmPwH8\r\n\
                    #EXTINF:-1,No artist here\r\nhttps://www.youtube.com/watch?v=FGBhQbmPwH9&list=x\r\n\
                    https://open.spotify.com/track/abc\r\n/not/scanned.mp3\r\n\
                    https://music.youtube.com/playlist?list=PLx\r\n";
        let got = read(text, None, &HashMap::new());
        assert_eq!(got.missing, 3, "a Spotify link, an unknown file, a whole playlist");
        assert_eq!(got.songs.len(), 2);
        let (a, b) = (&got.songs[0], &got.songs[1]);
        assert_eq!((a.title.as_str(), a.artists.as_str()), ("One More Time", "Daft Punk"));
        assert_eq!(a.duration.as_deref(), Some("3:20"));
        assert_eq!(
            a.thumbnail.as_deref(),
            Some("https://i.ytimg.com/vi/FGBhQbmPwH8/mqdefault.jpg")
        );
        assert_eq!(
            (b.title.as_str(), b.artists.as_str(), &b.duration),
            ("No artist here", "", &None)
        );
    }

    #[test]
    fn a_file_entry_plays_only_when_the_scan_knows_it() {
        let known = SongItem { video_id: "LOCAL:/m/x/b.mp3".into(), ..Default::default() };
        let spaced = SongItem { video_id: "LOCAL:/m/x/d.mp3 ".into(), ..Default::default() };
        let local = HashMap::from([
            (PathBuf::from("/m/x/b.mp3"), known.clone()),
            (PathBuf::from("/m/x/d.mp3 "), spaced.clone()),
        ]);
        let text = "b.mp3\nfile:///m/x/b.mp3\nfile:///m/x/c.mp3\n  b.mp3\nd.mp3 \n";
        let got = read(text, Some(Path::new("/m/x")), &local);
        assert_eq!(got.songs, vec![known.clone(), known.clone(), known, spaced]);
        assert_eq!(got.missing, 1);
        // A length no song has does not wrap into a negative one on the way out.
        let long = SongItem { duration: Some(format!("{}:00", u64::MAX)), ..Default::default() };
        assert!(write("T", &[long]).contains("#EXTINF:-1,"));
    }

    #[test]
    fn a_row_from_a_file_is_trusted_only_as_far_as_it_must_be() {
        let mut r = song("dQw4w9WgXcQ", "T", "A", "1:00");
        r.thumbnail = Some("https://tracker.example/pixel.png".into());
        r.counterpart = Some("../../etc".into());
        r.added_by = Some("someone".into());
        let row = serde_json::to_string(&r).unwrap();
        // A row naming another video than its link is not taken.
        let text = format!(
            "{ROW}{row}\nhttps://music.youtube.com/watch?v=dQw4w9WgXcQ\n\
             {ROW}{row}\nhttps://music.youtube.com/watch?v=aaaaaaaaaaa\n"
        );
        let got = read(&text, None, &HashMap::new());
        let first = &got.songs[0];
        assert_eq!(
            (first.thumbnail.clone(), first.counterpart.clone(), first.added_by.clone()),
            (None, None, None)
        );
        assert_eq!(first.title, "T");
        assert_eq!(got.songs[1].video_id, "aaaaaaaaaaa");
        assert_eq!(got.songs[1].title, "aaaaaaaaaaa", "no name to go on but the id");
        // An id that is not one never reaches the player.
        assert_eq!(read("https://youtu.be/bad\n", None, &HashMap::new()).missing, 1);
    }
}
