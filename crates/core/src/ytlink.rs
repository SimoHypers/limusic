//! A pasted YouTube or YouTube Music link turned into something the app can open (#63), the same
//! rules as the web UI's `ytlink.ts`. Some playlists are only reachable by URL: they never show up
//! in search or the library. Pure: the caller decides what "open" means.

use reqwest::Url;

#[derive(Clone, Debug, PartialEq)]
pub struct LinkTarget {
    /// `song`, `album`, `playlist` or `artist`, as `BrowseItem::kind`.
    pub kind: &'static str,
    pub id: String,
    /// The `t=` / `start=` offset in seconds, only ever on a song.
    pub start: Option<f64>,
    /// A collaboration invite's `jct`, only ever on a playlist.
    pub collab_token: Option<String>,
}

fn target(kind: &'static str, id: String) -> LinkTarget {
    LinkTarget { kind, id, start: None, collab_token: None }
}

/// `parseYtStart`: `90`, `1m30s`, `1h2m3s`.
fn parse_start(text: &str) -> Option<f64> {
    let text = text.trim().to_ascii_lowercase();
    if text.is_empty() {
        return None;
    }
    if text.bytes().all(|b| b.is_ascii_digit()) {
        return text.parse().ok();
    }
    let (mut total, mut num, mut last, mut any) = (0f64, String::new(), 0u8, false);
    for c in text.chars() {
        if c.is_ascii_digit() {
            num.push(c);
            continue;
        }
        // h, m, s each once and in that order, each after a number.
        let (rank, unit) = match c {
            'h' => (1, 3600.),
            'm' => (2, 60.),
            's' => (3, 1.),
            _ => return None,
        };
        if rank <= last || num.is_empty() {
            return None;
        }
        total += num.parse::<f64>().ok()? * unit;
        num.clear();
        last = rank;
        any = true;
    }
    (any && num.is_empty()).then_some(total)
}

fn song(id: &str, u: &Url) -> LinkTarget {
    let q = |k: &str| u.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned());
    let start = q("t").or_else(|| q("start")).and_then(|s| parse_start(&s)).filter(|s| *s > 0.);
    LinkTarget { start, ..target("song", id.to_owned()) }
}

/// `None` for anything that is not a YouTube link we know how to open. A bare host
/// ("music.youtube.com/playlist?list=...") counts: that is what a copy out of a chat often is.
pub fn parse(input: &str) -> Option<LinkTarget> {
    let text = input.trim();
    if text.is_empty() || text.contains(char::is_whitespace) {
        return None;
    }
    let has_scheme = text.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("http://"))
        || text.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://"));
    let u =
        if has_scheme { Url::parse(text) } else { Url::parse(&format!("https://{text}")) }.ok()?;
    let host = u.host_str()?;
    // music., www., m., or none of them.
    let ours = |d: &str| host == d || host.ends_with(&format!(".{d}"));
    if !ours("youtube.com") && !ours("youtu.be") {
        return None;
    }
    let mut segs = u.path().trim_start_matches('/').split('/');
    let (seg, rest) = (segs.next().unwrap_or(""), segs.next().unwrap_or(""));
    if ours("youtu.be") {
        return (!seg.is_empty()).then(|| song(seg, &u));
    }
    let q = |k: &str| u.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned());
    // A watch link with both a video and a list is a track played out of a playlist; the track is
    // what was shared.
    if let Some(v) = q("v").filter(|v| !v.is_empty()) {
        return Some(song(&v, &u));
    }
    if let Some(list) = q("list").filter(|l| !l.is_empty()) {
        // Playlist browse ids carry a `VL` the URL leaves out. An album shared as its `OLAK5uy_`
        // playlist opens as a playlist of the same tracks.
        let id = format!("VL{}", list.strip_prefix("VL").unwrap_or(&list));
        let collab_token = q("jct").map(|j| j.trim().to_owned()).filter(|j| !j.is_empty());
        return Some(LinkTarget { collab_token, ..target("playlist", id) });
    }
    if rest.is_empty() {
        return None;
    }
    let rest = rest.to_owned();
    match seg {
        "channel" => Some(target("artist", rest)),
        // YTM's own pages: albums, playlists and artists all live under /browse.
        "browse" if rest.starts_with("MPRE") => Some(target("album", rest)),
        "browse" if rest.starts_with("VL") => Some(target("playlist", rest)),
        "browse" if rest.starts_with("UC") => Some(target("artist", rest)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind_id(s: &str) -> Option<(&'static str, String)> {
        parse(s).map(|t| (t.kind, t.id))
    }

    #[test]
    fn opens_every_kind_of_link() {
        let p = Some(("playlist", "VLPLabc".to_owned()));
        assert_eq!(kind_id("https://music.youtube.com/playlist?list=PLabc"), p);
        assert_eq!(kind_id("music.youtube.com/playlist?list=VLPLabc"), p);
        assert_eq!(kind_id("https://music.youtube.com/browse/VLPLabc"), p);
        let s = Some(("song", "dQw4w9WgXcQ".to_owned()));
        assert_eq!(kind_id("https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=RDAMx"), s);
        assert_eq!(kind_id("https://youtu.be/dQw4w9WgXcQ?si=x"), s);
        assert_eq!(kind_id("m.youtube.com/watch?v=dQw4w9WgXcQ"), s);
        assert_eq!(
            kind_id("https://music.youtube.com/browse/MPREb_x"),
            Some(("album", "MPREb_x".into()))
        );
        assert_eq!(
            kind_id("https://music.youtube.com/channel/UCx"),
            Some(("artist", "UCx".into()))
        );
        assert_eq!(kind_id("https://music.youtube.com/browse/UCx"), Some(("artist", "UCx".into())));
    }

    #[test]
    fn refuses_what_is_not_a_link_we_open() {
        for s in [
            "",
            "hello world",
            "dQw4w9WgXcQ",
            "https://notyoutube.com/watch?v=x",
            "https://music.youtube.com/",
            "https://music.youtube.com/browse/FEmusic_home",
            "https://youtu.be/",
        ] {
            assert_eq!(parse(s), None, "{s}");
        }
    }

    #[test]
    fn keeps_the_start_and_the_invite() {
        assert_eq!(parse("youtu.be/abc?t=1m30s").unwrap().start, Some(90.));
        assert_eq!(parse("youtu.be/abc?t=95").unwrap().start, Some(95.));
        assert_eq!(parse("youtu.be/abc?t=1h2m3s").unwrap().start, Some(3723.));
        assert_eq!(parse("youtu.be/abc?t=3m1h").unwrap().start, None);
        assert_eq!(parse("youtu.be/abc?t=x").unwrap().start, None);
        let p = parse("music.youtube.com/playlist?list=PLx&jct=tok").unwrap();
        assert_eq!(p.collab_token.as_deref(), Some("tok"));
    }
}
