//! Invites for Listen Together rooms, as the web UI writes and reads them (`ui/src/lib/invite.ts`):
//! `CODE` on the default server, `CODE@host` on any other, and a room's link. A front-end without
//! the web's copy uses these; the two must agree, or one app's invite means nothing to the other.

/// What an invite names: the server (empty for the built-in default) and the room code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invite {
    pub server: String,
    pub code: String,
}

/// The invite a guest is sent. `wss://` and a `/ws` path are implied, so the usual one stays short
/// and typable; on the default server (`server` empty) it is the bare code, so a host on the
/// default never shares a hostname.
pub fn make(server: &str, code: &str) -> String {
    if server.is_empty() {
        return code.to_owned();
    }
    let s = server.strip_prefix("wss://").unwrap_or(server);
    // `/ws` is dropped only when it is the whole path: `parse` adds it back only to a bare host.
    let s = match s.split_once('/') {
        Some((host, "ws")) => host,
        _ => s,
    };
    format!("{code}@{s}")
}

/// The room as a link, because chat apps only make https clickable: limusic.app/listen/ shows the
/// invite and hands it to `limusic://listen/<invite>`. The invite rides in the fragment, so it
/// never reaches a server.
pub fn make_link(server: &str, code: &str) -> String {
    if code.is_empty() {
        return String::new();
    }
    format!("https://limusic.app/listen/#{}", encode_uri(&make(server, code)))
}

/// The invite in a room link, or `None` for anything that is not one.
pub fn parse_link(raw: &str) -> Option<Invite> {
    let s = raw.trim();
    let lower = s.to_ascii_lowercase();
    let rest = if lower.starts_with("limusic://listen/") {
        let rest = &s["limusic://listen/".len()..];
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        if rest.contains(['/', '?', '#']) || rest.contains(char::is_whitespace) {
            return None;
        }
        rest
    } else {
        let rest = ["https://limusic.app/listen/#", "https://limusic.app/listen#"]
            .iter()
            .find(|p| lower.starts_with(*p))
            .map(|p| &s[p.len()..])?;
        if rest.contains(char::is_whitespace) {
            return None;
        }
        rest
    };
    if rest.is_empty() {
        return None;
    }
    let decoded = urlencoding::decode(rest).ok()?;
    // A link inside a link is no invite, and parsing it again would recurse once per layer.
    if has_scheme(&decoded) {
        return None;
    }
    parse(&decoded).filter(|i| !i.code.is_empty())
}

/// What the Join field was given: a bare code (the default server), `CODE@host`, a room link, or
/// an invite from before 0.6.5 (`LMSC~<base64(server|code)>`). A pasted URL is a room link or
/// nothing: never read as a room code.
pub fn parse(raw: &str) -> Option<Invite> {
    let s = raw.trim();
    if has_scheme(s) {
        return parse_link(s);
    }
    if let Some(old) = s.strip_prefix("LMSC~") {
        use base64::Engine as _;
        let bytes = base64::engine::general_purpose::STANDARD.decode(old).ok()?;
        let text = String::from_utf8(bytes).ok()?;
        let mut parts = text.split('|');
        let server = parts.next().unwrap_or_default().to_owned();
        let code = parts.next().unwrap_or_default().to_uppercase();
        return Some(Invite { server, code });
    }
    let Some(at) = s.rfind('@') else {
        return Some(Invite { server: String::new(), code: s.to_uppercase() });
    };
    let mut server = s[at + 1..].to_owned();
    if !server.starts_with("ws://") && !server.starts_with("wss://") {
        server = format!("wss://{server}");
    }
    if !server.split_once("://").is_some_and(|(_, rest)| rest.contains('/')) {
        server.push_str("/ws");
    }
    Some(Invite { server, code: s[..at].to_uppercase() })
}

/// `^[a-z][a-z0-9+.-]*://`, any case.
fn has_scheme(s: &str) -> bool {
    let Some((scheme, _)) = s.split_once("://") else { return false };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
}

/// JavaScript's `encodeURI`: everything but its reserved and unreserved characters escaped.
fn encode_uri(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'();/?:@&=+$,#".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room(server: &str, code: &str) -> Option<Invite> {
        Some(Invite { server: server.into(), code: code.into() })
    }

    // The cases of `ui/src/lib/invite.check.ts`, which holds the web's copy.
    #[test]
    fn links() {
        assert_eq!(make_link("", "K7QX2M"), "https://limusic.app/listen/#K7QX2M");
        assert_eq!(
            make_link("wss://sync.example.com/ws", "K7QX2M"),
            "https://limusic.app/listen/#K7QX2M@sync.example.com"
        );
        assert_eq!(make_link("", ""), "");
        for server in [
            "",
            "wss://sync.example.com/ws",
            "ws://127.0.0.1:8080/ws",
            "wss://h.example/x/y",
            "wss://h.example/proxy/ws",
        ] {
            assert_eq!(
                parse_link(&make_link(server, "K7QX2M")),
                room(server, "K7QX2M"),
                "{server}"
            );
            let deep = format!("limusic://listen/{}", urlencoding::encode(&make(server, "K7QX2M")));
            assert_eq!(parse_link(&deep), room(server, "K7QX2M"), "{server}");
        }
        assert_eq!(parse_link("  LIMUSIC://listen/k7qx2m/ "), room("", "K7QX2M"));
        assert_eq!(parse_link("https://limusic.app/listen#k7qx2m"), room("", "K7QX2M"));
        for bad in [
            "",
            "K7QX2M",
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://limusic.app/listen/",
            "https://limusic.app/listen/#",
            "https://evil.example/listen/#K7QX2M",
            "limusic://other/K7QX2M",
            "limusic://listen",
            "limusic://listen/a/b",
            "limusic://listen/%E0%A4%A",
            "https://limusic.app/listen/#https://limusic.app/listen/%23K7QX2M",
        ] {
            assert_eq!(parse_link(bad), None, "{bad}");
        }
    }

    #[test]
    fn join_field() {
        assert_eq!(parse("k7qx2m"), room("", "K7QX2M"));
        assert_eq!(parse("k7qx2m@sync.example.com"), room("wss://sync.example.com/ws", "K7QX2M"));
        assert_eq!(parse("https://limusic.app/listen/#K7QX2M"), room("", "K7QX2M"));
        assert_eq!(parse("https://music.youtube.com/"), None);
        assert_eq!(
            parse("LMSC~d3NzOi8vaC5leGFtcGxlL3dzfGs3cXgybQ=="),
            room("wss://h.example/ws", "K7QX2M")
        );
    }
}
