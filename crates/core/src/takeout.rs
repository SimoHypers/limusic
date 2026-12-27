//! Google Takeout's watch history into the listening stats (#867): years of YouTube Music plays,
//! so the stats, the Recap and On Repeat don't start from an empty page. Read here and written as
//! `listens` rows with an origin of their own ([`ORIGIN`]), which keeps them off linked devices and
//! lets them be taken out again.
//!
//! The file says what was played and when, never for how long. That is worked out from the gap to
//! the next entry (a song skipped after ten seconds never counted here either) and the song's
//! length where a play of it is already on record.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read, Seek as _};
use std::path::Path;

use innertube::models::metadata::ArtistRun;
use innertube::SongItem;
use serde::de::IgnoredAny;
use serde::Deserialize;

use crate::db::Db;

/// What marks an imported play in `listens.origin`. No device id looks like it.
pub const ORIGIN: &str = "takeout";

/// A song of unknown length, in seconds: about what one lasts.
const USUAL: i64 = 210;
/// A play this close to one already counted is the same one: Limusic reports its plays to YouTube
/// as they count, so they come back in the export.
const SAME: i64 = 5 * 60;
/// A year of heavy use is about 10 MB.
const MAX_BYTES: u64 = 1 << 30;
/// Rows written before the database is let go again, so the window never waits on a long import.
const BATCH: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not readable, or JSON that breaks off.
    Broken,
    /// The history as a web page, which is what Google makes unless told otherwise.
    Html,
    /// No watch history in it.
    Unknown,
    /// A watch history without YouTube Music.
    NoMusic,
}

/// What an export holds, ready to [`save`].
#[derive(Debug, Default)]
pub struct Import {
    /// Video id, start (unix secs) and seconds heard, oldest first. Only the plays not here yet.
    pub plays: Vec<(String, i64, i64)>,
    /// The songs of `plays`, as the `SongItem` JSON a play is stored with.
    songs: HashMap<String, String>,
    /// Counted here already, by Limusic or an earlier import.
    pub known: usize,
    /// Over before they would have counted.
    pub skipped: usize,
    /// Taken off YouTube since: the export has no name for them.
    pub gone: usize,
}

impl Import {
    pub fn songs(&self) -> usize {
        self.songs.len()
    }
}

#[derive(Deserialize)]
struct Entry {
    #[serde(default)]
    header: String,
    #[serde(default)]
    title: String,
    #[serde(default, rename = "titleUrl")]
    url: String,
    #[serde(default)]
    subtitles: Vec<Channel>,
    #[serde(default)]
    time: String,
    /// "From Google Ads".
    #[serde(default)]
    details: Vec<IgnoredAny>,
}

#[derive(Deserialize)]
struct Channel {
    #[serde(default)]
    name: String,
    #[serde(default)]
    url: String,
}

/// Read an export, the zip as Google sends it or the JSON inside. Blocks: call it off the main
/// thread.
pub fn read(path: &Path, db: &Db) -> Result<Import, Refused> {
    let entries = entries(path)?;
    let lengths = db
        .song_heard()
        .into_iter()
        .filter_map(|(json, ..)| {
            let s: SongItem = serde_json::from_str(&json).ok()?;
            let secs = crate::state::parse_duration_ms(s.duration.as_deref()) / 1000;
            (secs > 0).then_some((s.video_id, secs))
        })
        .collect();
    plan(&entries, &lengths, &db.listen_times())
}

/// Write it down. False when the database refused, part of it in: importing again adds the rest.
pub fn save(db: &Db, import: &Import) -> bool {
    import.plays.chunks(BATCH).all(|plays| {
        let rows: Vec<_> = plays
            .iter()
            .map(|(id, at, secs)| (id.clone(), *at, *secs, import.songs[id].clone()))
            .collect();
        db.save_received_listens(ORIGIN, &rows)
    })
}

fn entries(path: &Path) -> Result<Vec<Entry>, Refused> {
    // `is_file`: a pipe or a device would be read forever.
    if !path.is_file() {
        return Err(Refused::Broken);
    }
    let mut file = File::open(path).map_err(|_| Refused::Broken)?;
    let mut head = Vec::new();
    (&mut file).take(64).read_to_end(&mut head).map_err(|_| Refused::Broken)?;
    file.rewind().map_err(|_| Refused::Broken)?;
    if !head.starts_with(b"PK") {
        let head = String::from_utf8_lossy(&head);
        return match head.trim_start_matches('\u{feff}').trim_start().chars().next() {
            Some('[') => parse(file).map_err(|_| Refused::Broken),
            Some('<') => Err(Refused::Html),
            _ => Err(Refused::Unknown),
        };
    }
    // The folder and the file are named in the account's language, so every JSON is tried, and
    // what isn't a list of entries falls out. A Takeout can hold gigabytes of videos too: only
    // the JSON is unpacked.
    let mut zip = zip::ZipArchive::new(BufReader::new(file)).map_err(|_| Refused::Broken)?;
    let names: Vec<String> = zip.file_names().map(str::to_owned).collect();
    let ends = |n: &str, ext: &str| n.to_lowercase().ends_with(ext);
    let mut out = Vec::new();
    for name in names.iter().filter(|n| ends(n, ".json")) {
        match parse(zip.by_name(name).map_err(|_| Refused::Broken)?) {
            Ok(part) => out.extend(part),
            // Another kind of file.
            Err(e) if e.is_data() => {}
            // One that breaks off: half a history must not pass for all of it.
            Err(_) => return Err(Refused::Broken),
        }
    }
    // Every Takeout has this page, whatever format was picked.
    let page = |n: &String| ends(n, ".html") && !n.ends_with("archive_browser.html");
    if !out.iter().any(|e| video(&e.url).is_some()) && names.iter().any(page) {
        return Err(Refused::Html);
    }
    Ok(out)
}

fn parse(from: impl Read) -> serde_json::Result<Vec<Entry>> {
    serde_json::from_reader(BufReader::new(from.take(MAX_BYTES)))
}

/// `lengths`: seconds per song known here. `here`: when each song was already heard, and whether
/// an import put it there.
fn plan(
    entries: &[Entry],
    lengths: &HashMap<String, i64>,
    here: &[(String, i64, bool)],
) -> Result<Import, Refused> {
    // Everything watched, videos too: whatever came next ended the song before it. Ads don't, they
    // are listed but nobody chose them.
    let mut watched: Vec<(i64, &str, &Entry)> = entries
        .iter()
        .filter(|e| e.details.is_empty())
        .filter_map(|e| Some((unix(&e.time)?, video(&e.url)?, e)))
        .collect();
    if watched.is_empty() {
        return Err(Refused::Unknown);
    }
    watched.sort_by_key(|w| w.0);
    if !watched.iter().any(|w| music(w.2)) {
        return Err(Refused::NoMusic);
    }
    let mut heard: HashMap<&str, Vec<(i64, bool)>> = HashMap::new();
    for (id, at, imported) in here {
        heard.entry(id).or_default().push((*at, *imported));
    }
    let (before, after) = wrapping(&watched);

    let mut out = Import::default();
    let mut seen = HashSet::new();
    for (i, &(at, id, e)) in watched.iter().enumerate() {
        // Two exports in one zip hold the same play twice.
        if !music(e) || !seen.insert((at, id)) {
            continue;
        }
        let title = e.title.strip_prefix(&*before).unwrap_or(&e.title);
        let title = title.strip_suffix(&*after).unwrap_or(title).trim();
        // A video taken down is listed by its address.
        if title.is_empty() || title.starts_with("https://") {
            out.gone += 1;
            continue;
        }
        let same = |&(t, imported): &(i64, bool)| match imported {
            true => t == at,
            false => (t - at).abs() <= SAME,
        };
        if heard.get(id).is_some_and(|h| h.iter().any(same)) {
            out.known += 1;
            continue;
        }
        let known = lengths.get(id).copied();
        let gap = watched[i + 1..].iter().map(|w| w.0 - at).find(|&g| g > 0).unwrap_or(i64::MAX);
        let secs = gap.min(known.unwrap_or(USUAL));
        if (secs as f64) < crate::state::history_threshold(known.unwrap_or(0) as f64) {
            out.skipped += 1;
            continue;
        }
        out.plays.push((id.to_owned(), at, secs));
        if !out.songs.contains_key(id) {
            let json = serde_json::to_string(&song(id, title, e.subtitles.first()));
            out.songs.insert(id.to_owned(), json.unwrap_or_default());
        }
    }
    Ok(out)
}

fn music(e: &Entry) -> bool {
    e.header == "YouTube Music"
}

/// The song as the export knows it. One heard here before keeps its own entry, and playing it
/// fills in the album and the rest.
fn song(id: &str, title: &str, by: Option<&Channel>) -> SongItem {
    let name = by.map_or("", |c| c.name.trim());
    // The channel YouTube makes for an artist: an audio track. Anything else is a video.
    let topic = name.strip_suffix(" - Topic");
    // Where it puts a track it knows no artist's channel for.
    let artist = topic.unwrap_or(name);
    let artist = if topic == Some("Release") { "" } else { artist };
    let channel = by.and_then(|c| c.url.rsplit('/').next()).filter(|id| id.starts_with("UC"));
    let channel = channel.filter(|_| !artist.is_empty()).map(str::to_owned);
    SongItem {
        video_id: id.to_owned(),
        title: title.to_owned(),
        artists: artist.to_owned(),
        artist_id: channel.clone(),
        // Linked, so "Earth, Wind & Fire" isn't read as a list of names.
        artist_runs: channel
            .map(|id| ArtistRun { text: artist.to_owned(), id: Some(id) })
            .into_iter()
            .collect(),
        thumbnail: Some(format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg")),
        is_video: topic.is_none(),
        ..Default::default()
    }
}

fn video(url: &str) -> Option<&str> {
    let id = url.split_once("watch?v=")?.1;
    let id = id.split(['&', '#']).next()?;
    let ok = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    (id.len() == 11 && id.chars().all(ok)).then_some(id)
}

const ENGLISH: &str = "Watched ";

/// What stands before and after every title, which is written as a sentence in the account's
/// language: "Watched …", "… angesehen". Read off the file, since nine in ten names have nothing
/// else in common; from too few of them it is taken to be English.
fn wrapping(watched: &[(i64, &str, &Entry)]) -> (String, String) {
    let titles: HashSet<&str> = watched.iter().map(|w| w.2.title.as_str()).take(5000).collect();
    if titles.len() < 20 {
        return (ENGLISH.into(), String::new());
    }
    let before = common(titles.iter().map(|t| t.chars().collect()).collect());
    // Known to the letter, so names that all start alike keep their start.
    if before.starts_with(&ENGLISH.chars().collect::<Vec<_>>()) {
        return (ENGLISH.into(), String::new());
    }
    let after = common(titles.iter().map(|t| t.chars().rev().collect()).collect());
    (before.into_iter().collect(), after.into_iter().rev().collect())
}

/// The longest start that more than nine in ten share.
fn common(mut of: Vec<Vec<char>>) -> Vec<char> {
    let need = of.len() * 9 / 10;
    let mut out = Vec::new();
    loop {
        let mut next: HashMap<char, usize> = HashMap::new();
        for t in &of {
            if let Some(c) = t.get(out.len()) {
                *next.entry(*c).or_default() += 1;
            }
        }
        let Some((c, _)) = next.into_iter().find(|(_, n)| *n > need) else { return out };
        of.retain(|t| t.get(out.len()) == Some(&c));
        out.push(c);
    }
}

/// "2024-03-01T12:34:56.789Z" as unix seconds. Takeout writes UTC.
fn unix(time: &str) -> Option<i64> {
    let (date, clock) = time.strip_suffix('Z')?.split_once('T')?;
    let three = |s: &str, by: char| -> Option<[i64; 3]> {
        let n: Vec<i64> = s.split(by).map(|p| p.parse().ok()).collect::<Option<_>>()?;
        n.try_into().ok()
    };
    let [y, m, d] = three(date, '-')?;
    let [h, min, s] = three(clock.split('.').next()?, ':')?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || !(1970..10000).contains(&y) {
        return None;
    }
    // Days since 1970, with the year starting in March so the leap day comes last.
    let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    let days = y * 365 + y / 4 - y / 100 + y / 400 + (m * 153 + 2) / 5 + d - 1 - 719_468;
    Some(days * 86_400 + h * 3600 + min * 60 + s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(header: &str, title: &str, id: &str, by: &str, time: &str) -> serde_json::Value {
        serde_json::json!({
            "header": header,
            "title": title,
            "titleUrl": format!("https://www.youtube.com/watch?v={id}"),
            "subtitles": [{ "name": by, "url": "https://www.youtube.com/channel/UCabc" }],
            "time": time,
            "products": ["YouTube"],
            "activityControls": ["YouTube watch history"]
        })
    }

    fn list(entries: serde_json::Value) -> Vec<Entry> {
        serde_json::from_value(entries).unwrap()
    }

    const M: &str = "YouTube Music";

    #[test]
    fn the_time_of_an_entry() {
        assert_eq!(unix("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix("2024-02-29T12:34:56.789Z"), Some(1_709_210_096));
        assert_eq!(unix("2000-03-01T00:00:00.1Z"), Some(951_868_800));
        assert_eq!(unix("Mar 1, 2024, 12:34:56 PM UTC"), None);
    }

    #[test]
    fn plays_and_what_is_left_out() {
        // Newest first, as Google writes it.
        let mut raw = serde_json::json!([
            entry(M, "Watched Last One", "aaaaaaaaaa1", "Ann, Bob & Cy - Topic", "2024-03-01T10:20:00Z"),
            entry("YouTube", "Watched Some Video", "aaaaaaaaaa2", "A Channel", "2024-03-01T10:11:40Z"),
            entry(M, "Watched Cut By A Video", "aaaaaaaaaa3", "Ann - Topic", "2024-03-01T10:10:00Z"),
            entry(M, "Watched https://www.youtube.com/watch?v=aaaaaaaaaa4", "aaaaaaaaaa4", "", "2024-03-01T10:08:00Z"),
            entry(M, "Watched Counted Here", "aaaaaaaaaa5", "Ann - Topic", "2024-03-01T10:05:00Z"),
            entry(M, "Watched Skipped", "aaaaaaaaaa6", "Ann - Topic", "2024-03-01T10:04:50Z"),
            entry(M, "Watched Known Length", "aaaaaaaaaa7", "Release - Topic", "2024-03-01T10:00:00Z"),
            { "header": "YouTube", "title": "Searched for songs",
              "titleUrl": "https://www.youtube.com/results?search_query=songs", "time": "2024-03-01T09:00:00Z" }
        ]);
        // An ad ten seconds into the last one doesn't end it.
        let mut ad =
            entry("YouTube", "Watched Buy This", "aaaaaaaaaa8", "Shop", "2024-03-01T10:20:10Z");
        ad["details"] = serde_json::json!([{ "name": "From Google Ads" }]);
        raw.as_array_mut().unwrap().insert(0, ad);

        let at = |t: &str| unix(t).unwrap();
        let here = [("aaaaaaaaaa5".to_owned(), at("2024-03-01T10:05:32Z"), false)];
        let lengths = HashMap::from([("aaaaaaaaaa7".to_owned(), 185)]);
        let got = plan(&list(raw), &lengths, &here).unwrap();
        let plays: Vec<_> = got.plays.iter().map(|(id, _, secs)| (id.as_str(), *secs)).collect();
        assert_eq!(plays, [("aaaaaaaaaa7", 185), ("aaaaaaaaaa3", 100), ("aaaaaaaaaa1", USUAL)]);
        assert_eq!((got.known, got.skipped, got.gone, got.songs()), (1, 1, 1, 3));

        let song = |id: &str| serde_json::from_str::<SongItem>(&got.songs[id]).unwrap();
        let s = song("aaaaaaaaaa1");
        assert_eq!((&*s.title, &*s.artists, s.is_video), ("Last One", "Ann, Bob & Cy", false));
        assert_eq!(s.artist_runs[0].id.as_deref(), Some("UCabc"));
        assert!(song("aaaaaaaaaa7").artists.is_empty(), "not an artist called Release");
    }

    #[test]
    fn a_title_in_any_language() {
        let row = |i: usize| {
            let name = format!("{}{i}", ["Moon", "Sun", "Über", "X"][i % 4]);
            let time = format!("2024-03-01T10:{:02}:00Z", i * 2);
            entry(M, &format!("„{name}“ angesehen"), &format!("aaaaaaaaa{i:02}"), "Ann", &time)
        };
        let got = plan(&list((0..25).map(row).collect()), &HashMap::new(), &[]).unwrap();
        assert_eq!(got.plays.len(), 25);
        let s: SongItem = serde_json::from_str(&got.songs["aaaaaaaaa02"]).unwrap();
        assert_eq!((&*s.title, s.is_video), ("Über2", true));

        let row = |i: usize| {
            let time = format!("2024-03-01T10:{:02}:00Z", i * 2);
            entry(
                M,
                &format!("Watched Symphony No. {i}"),
                &format!("aaaaaaaaa{i:02}"),
                "Ann",
                &time,
            )
        };
        let twice = (0..50).map(|i| row(i % 25)).collect();
        let got = plan(&list(twice), &HashMap::new(), &[]).unwrap();
        assert_eq!(got.plays.len(), 25, "two exports of the same plays");
        let s: SongItem = serde_json::from_str(&got.songs["aaaaaaaaa03"]).unwrap();
        assert_eq!(s.title, "Symphony No. 3");
    }

    #[test]
    fn files_and_a_second_import() {
        use std::io::Write as _;
        let dir = std::env::temp_dir().join(format!("limusic-takeout-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("t.sqlite")).unwrap();
        let file = |name: &str, bytes: &[u8]| {
            std::fs::write(dir.join(name), bytes).unwrap();
            dir.join(name)
        };
        let packed = |files: &[(&str, &str)]| {
            let mut buf = std::io::Cursor::new(Vec::new());
            let mut z = zip::ZipWriter::new(&mut buf);
            for (name, body) in files {
                z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
                z.write_all(body.as_bytes()).unwrap();
            }
            z.finish().unwrap();
            buf.into_inner()
        };
        let history = serde_json::json!([
            entry(M, "Watched One", "aaaaaaaaaa1", "Ann - Topic", "2024-03-01T10:00:00Z"),
            entry(M, "Watched Two", "aaaaaaaaaa2", "Ann - Topic", "2024-03-01T10:04:00Z")
        ])
        .to_string();
        let page = ("Takeout/archive_browser.html", "<html>");

        let zip = file(
            "a.zip",
            &packed(&[
                page,
                ("Takeout/YouTube/Verlauf/Suchverlauf.json", "[]"),
                ("Takeout/YouTube/Verlauf/Wiedergabeverlauf.json", &history),
                ("Takeout/YouTube/other.json", "{}"),
            ]),
        );
        let got = read(&zip, &db).unwrap();
        assert_eq!(got.plays.len(), 2);
        assert!(save(&db, &got));
        assert_eq!(db.listens_from(ORIGIN), 2);
        let again = read(&file("b.json", history.as_bytes()), &db).unwrap();
        assert_eq!((again.plays.len(), again.known), (0, 2));
        // Never sent to a linked device, and out again without touching the plays counted here.
        assert!(db.own_listens_since(0, 10).is_empty());
        db.record_listen("aaaaaaaaaa1", "{}", 5, 30);
        db.forget_listens_from(ORIGIN);
        assert_eq!((db.listens_from(ORIGIN), db.listens_from("")), (0, 1));
        assert!(db.heard_song("aaaaaaaaaa1").is_some() && db.heard_song("aaaaaaaaaa2").is_none());

        let why = |name: &str, bytes: &[u8]| read(&file(name, bytes), &db).unwrap_err();
        let web = packed(&[page, ("Takeout/YouTube/history/watch-history.html", "<html>")]);
        assert_eq!(why("c.zip", &web), Refused::Html);
        assert_eq!(why("d.html", b"\n<html>"), Refused::Html);
        assert_eq!(why("e.zip", &packed(&[page])), Refused::Unknown);
        let half = packed(&[("a/1.json", &history), ("a/2.json", &history[..history.len() - 9])]);
        assert_eq!(why("i.zip", &half), Refused::Broken);
        assert_eq!(why("f.json", b"{\"tracks\": []}"), Refused::Unknown);
        assert_eq!(why("g.json", b"[{\"header\": \"You"), Refused::Broken);
        let video = entry("YouTube", "Watched V", "aaaaaaaaaa3", "C", "2024-03-01T10:00:00Z");
        assert_eq!(why("h.json", format!("[{video}]").as_bytes()), Refused::NoMusic);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
