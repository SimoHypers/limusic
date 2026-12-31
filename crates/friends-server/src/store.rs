//! The database: people, who is friends with whom, and what waits for them. Days rather than times
//! wherever a day will do.

use friends_protocol::{Blocked, Device, Face, Friend, Item, ItemKind, Link, Me, Status, Track};
use rand::Rng;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, Result, Row};
use sha2::{Digest, Sha256};

pub const DAY: i64 = 86_400;
const LINK_SECS: i64 = 7 * DAY;
const LINK_PEOPLE: u32 = 10;
const ITEM_SECS: i64 = 14 * DAY;
const REPORT_SECS: i64 = 90 * DAY;
/// Unseen for this many days, a person or a device is gone.
const UNSEEN_DAYS: i64 = 365;
/// This many people reporting somebody hide the name until it is changed, and the picture until that
/// is.
const REPORTS_HIDE: i64 = 3;

/// Each entry moves the schema one version up (`PRAGMA user_version`). Append, never edit.
const MIGRATIONS: &[&str] = &[
    r#"
CREATE TABLE people (
    id       TEXT PRIMARY KEY,
    name     TEXT NOT NULL,
    tint     INTEGER NOT NULL,
    cover    TEXT,
    photo    TEXT,                    -- photos.id
    sharing  INTEGER NOT NULL DEFAULT 1,
    hidden   INTEGER NOT NULL DEFAULT 0,  -- reported: 1 the name, 2 the picture, until each is changed
    recovery BLOB NOT NULL UNIQUE,    -- SHA-256
    made_day INTEGER NOT NULL,
    seen_day INTEGER NOT NULL
) WITHOUT ROWID;

CREATE TABLE sessions (
    hash     BLOB PRIMARY KEY,        -- SHA-256 of the device's key
    id       TEXT NOT NULL UNIQUE,
    person   TEXT NOT NULL REFERENCES people(id) ON DELETE CASCADE,
    device   TEXT NOT NULL,
    seen_day INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX sessions_person ON sessions(person);

-- One row each way. `shows`: person lets friend see what they play.
CREATE TABLE friends (
    person    TEXT NOT NULL REFERENCES people(id) ON DELETE CASCADE,
    friend    TEXT NOT NULL REFERENCES people(id) ON DELETE CASCADE,
    since_day INTEGER NOT NULL,
    shows     INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY (person, friend)
) WITHOUT ROWID;
CREATE INDEX friends_friend ON friends(friend);

CREATE TABLE blocks (
    person  TEXT NOT NULL REFERENCES people(id) ON DELETE CASCADE,
    blocked TEXT NOT NULL REFERENCES people(id) ON DELETE CASCADE,
    PRIMARY KEY (person, blocked)
) WITHOUT ROWID;
CREATE INDEX blocks_blocked ON blocks(blocked);

CREATE TABLE links (
    code    TEXT PRIMARY KEY,
    person  TEXT NOT NULL UNIQUE REFERENCES people(id) ON DELETE CASCADE,
    expires INTEGER NOT NULL,
    left_   INTEGER NOT NULL
) WITHOUT ROWID;

CREATE TABLE items (
    id     TEXT PRIMARY KEY,
    person TEXT NOT NULL REFERENCES people(id) ON DELETE CASCADE,  -- who it waits for
    sender TEXT NOT NULL REFERENCES people(id) ON DELETE CASCADE,
    kind   TEXT NOT NULL,             -- song | friend
    video  TEXT,
    track  TEXT,
    at     INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX items_person ON items(person, at);
CREATE INDEX items_sender ON items(sender);

CREATE TABLE photos (
    person TEXT PRIMARY KEY REFERENCES people(id) ON DELETE CASCADE,
    id     TEXT NOT NULL UNIQUE,
    jpeg   BLOB NOT NULL
);

CREATE TABLE reports (
    person   TEXT NOT NULL REFERENCES people(id) ON DELETE CASCADE,
    reporter TEXT NOT NULL REFERENCES people(id) ON DELETE CASCADE,
    name     TEXT NOT NULL,           -- as it was
    live     INTEGER NOT NULL DEFAULT 1,  -- 0 once the name or face was changed
    at       INTEGER NOT NULL,
    PRIMARY KEY (person, reporter)
) WITHOUT ROWID;
CREATE INDEX reports_reporter ON reports(reporter);
"#,
    r#"
ALTER TABLE people ADD COLUMN status TEXT NOT NULL DEFAULT 'on';  -- on | idle | dnd | off
ALTER TABLE people ADD COLUMN note TEXT NOT NULL DEFAULT '';
"#,
    // Two dates nothing ever read.
    r#"
ALTER TABLE people DROP COLUMN made_day;
ALTER TABLE friends DROP COLUMN since_day;
"#,
];

/// The database that is there. Never a new one by itself: a server on an empty file knows nobody, and
/// would sign every app out within seconds.
pub fn open(path: &str) -> std::result::Result<Connection, String> {
    let make = "for the first start ever, make one: limusic-friends admin new";
    let flags = OpenFlags::default() & !OpenFlags::SQLITE_OPEN_CREATE;
    let conn = Connection::open_with_flags(path, flags)
        .map_err(|e| format!("no database at {path} ({e}). {make}"))?;
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(|e| format!("{path}: {e}"))?;
    if version == 0 {
        return Err(format!("{path} is empty. {make}"));
    }
    init(conn).map_err(|e| format!("{path}: {e}"))
}

/// The first one. A database that is there already is opened and stays as it is.
pub fn create(path: &str) -> Result<Connection> {
    init(Connection::open(path)?)
}

pub fn init(mut conn: Connection) -> Result<Connection> {
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    // A deleted name, picture or friendship is gone from the file, not only from the tables.
    conn.pragma_update(None, "secure_delete", "ON")?;
    let version: usize = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(version) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", i + 1)?;
        tx.commit()?;
    }
    conn.pragma_update(None, "foreign_keys", "ON")?;
    Ok(conn)
}

pub fn hash(secret: &str) -> Vec<u8> {
    Sha256::digest(secret.as_bytes()).to_vec()
}

/// A random id: 96 bits, 16 characters.
pub fn new_id() -> String {
    base64::Engine::encode(&base64::prelude::BASE64_URL_SAFE_NO_PAD, rand::random::<[u8; 12]>())
}

/// A device's key: 256 bits.
fn new_key() -> String {
    base64::Engine::encode(&base64::prelude::BASE64_URL_SAFE_NO_PAD, rand::random::<[u8; 32]>())
}

/// `n` characters people can read out: 5 bits each, no I, L, O or U.
pub fn new_code(n: usize) -> String {
    const ABC: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut rng = rand::rngs::OsRng;
    (0..n).map(|_| ABC[rng.gen_range(0..32)] as char).collect()
}

fn day(now: i64) -> i64 {
    now / DAY
}

/// `name, tint, cover, photo, hidden` from column `i` on, as friends see them.
fn seen_as(r: &Row, i: usize) -> Result<(String, Face)> {
    let hidden: u8 = r.get(i + 4)?;
    let name = if hidden & 1 == 0 { r.get(i)? } else { "Friend".into() };
    let mut face = Face { tint: r.get(i + 1)?, ..Face::default() };
    if hidden & 2 == 0 {
        (face.cover, face.photo) = (r.get(i + 2)?, r.get(i + 3)?);
    }
    Ok((name, face))
}

// --- People -----------------------------------------------------------------------------------

/// Returns the person, their device's key and their recovery code.
pub fn new_person(
    conn: &mut Connection,
    name: &str,
    face: &Face,
    device: &str,
    now: i64,
) -> Result<(Me, String, String)> {
    let (id, recovery) = (new_id(), new_code(24));
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO people (id, name, tint, cover, recovery, seen_day)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![id, name, face.tint, face.cover, hash(&recovery), day(now)],
    )?;
    let key = new_session(&tx, &id, device, now)?;
    let me = me(&tx, &id)?;
    tx.commit()?;
    Ok((me, key, recovery))
}

pub fn new_session(conn: &Connection, person: &str, device: &str, now: i64) -> Result<String> {
    let key = new_key();
    conn.execute(
        "INSERT INTO sessions (hash, id, person, device, seen_day) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![hash(&key), new_id(), person, device, day(now)],
    )?;
    Ok(key)
}

/// `(person, session id)` of a device's key.
pub fn session(conn: &Connection, key: &str) -> Result<Option<(String, String)>> {
    conn.prepare_cached("SELECT person, id FROM sessions WHERE hash = ?1")?
        .query_row([hash(key)], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
}

/// Someone opened the app today.
pub fn seen(conn: &Connection, person: &str, session: &str, now: i64) -> Result<()> {
    let d = day(now);
    conn.execute("UPDATE people SET seen_day = ?2 WHERE id = ?1 AND seen_day <> ?2", (person, d))?;
    conn.execute(
        "UPDATE sessions SET seen_day = ?2 WHERE id = ?1 AND seen_day <> ?2",
        (session, d),
    )?;
    Ok(())
}

pub fn me(conn: &Connection, id: &str) -> Result<Me> {
    conn.prepare_cached(
        "SELECT name, tint, cover, photo, sharing, status, note FROM people WHERE id = ?1",
    )?
    .query_row([id], |r| {
        let face = Face { tint: r.get(1)?, cover: r.get(2)?, photo: r.get(3)? };
        let status = status_of(&r.get::<_, String>(5)?);
        let (name, sharing, note) = (r.get(0)?, r.get(4)?, r.get(6)?);
        Ok(Me { id: id.into(), name, face, sharing, status, note })
    })
}

fn status_of(word: &str) -> Status {
    match word {
        "off" => Status::Off,
        "idle" => Status::Idle,
        "dnd" => Status::Dnd,
        _ => Status::On,
    }
}

/// The status a person picked, and their line as friends may see it: not while they are reported.
pub fn mood(conn: &Connection, id: &str) -> Result<(Status, String)> {
    conn.prepare_cached("SELECT status, iif(hidden, '', note) FROM people WHERE id = ?1")?
        .query_row([id], |r| Ok((status_of(&r.get::<_, String>(0)?), r.get(1)?)))
}

pub fn set_status(conn: &Connection, id: &str, status: Status) -> Result<()> {
    let word = match status {
        Status::Off => "off",
        Status::Idle => "idle",
        Status::Dnd => "dnd",
        Status::On => "on",
    };
    conn.execute("UPDATE people SET status = ?2 WHERE id = ?1", (id, word))?;
    Ok(())
}

pub fn set_note(conn: &Connection, id: &str, note: &str) -> Result<()> {
    conn.execute("UPDATE people SET note = ?2 WHERE id = ?1", (id, note))?;
    Ok(())
}

/// A name or a picture that really is another one ends what was reported.
fn changed(conn: &Connection, id: &str, rows: usize) -> Result<()> {
    if rows > 0 {
        conn.execute("UPDATE reports SET live = 0 WHERE person = ?1", [id])?;
    }
    Ok(())
}

pub fn set_name(conn: &Connection, id: &str, name: &str) -> Result<()> {
    let sql = "UPDATE people SET name = ?2, hidden = hidden & 2 WHERE id = ?1 AND name <> ?2";
    changed(conn, id, conn.execute(sql, (id, name))?)
}

pub fn set_face(conn: &Connection, id: &str, face: &Face) -> Result<()> {
    conn.execute("UPDATE people SET tint = ?2 WHERE id = ?1", (id, face.tint))?;
    let rows = conn.execute(
        "UPDATE people SET cover = ?2, photo = NULL, hidden = hidden & 1
         WHERE id = ?1 AND (photo IS NOT NULL OR cover IS NOT ?2)",
        (id, &face.cover),
    )?;
    conn.execute("DELETE FROM photos WHERE person = ?1", [id])?;
    changed(conn, id, rows)
}

pub fn set_photo(conn: &mut Connection, id: &str, jpeg: &[u8]) -> Result<()> {
    let tx = conn.transaction()?;
    let photo = new_id();
    tx.execute(
        "INSERT INTO photos (person, id, jpeg) VALUES (?1, ?2, ?3)
         ON CONFLICT(person) DO UPDATE SET id = excluded.id, jpeg = excluded.jpeg",
        params![id, photo, jpeg],
    )?;
    let sql = "UPDATE people SET photo = ?2, cover = NULL, hidden = hidden & 1 WHERE id = ?1";
    let rows = tx.execute(sql, (id, &photo))?;
    changed(&tx, id, rows)?;
    tx.commit()
}

pub fn photo(conn: &Connection, id: &str) -> Result<Option<Vec<u8>>> {
    conn.query_row("SELECT jpeg FROM photos WHERE id = ?1", [id], |r| r.get(0)).optional()
}

pub fn set_sharing(conn: &Connection, id: &str, on: bool) -> Result<()> {
    conn.execute("UPDATE people SET sharing = ?2 WHERE id = ?1", (id, on))?;
    Ok(())
}

/// Everything about them goes with the row (`ON DELETE CASCADE`).
pub fn delete_person(conn: &Connection, id: &str) -> Result<bool> {
    Ok(conn.execute("DELETE FROM people WHERE id = ?1", [id])? > 0)
}

pub fn new_recovery(conn: &Connection, id: &str) -> Result<String> {
    let code = new_code(24);
    conn.execute("UPDATE people SET recovery = ?2 WHERE id = ?1", params![id, hash(&code)])?;
    Ok(code)
}

pub fn recover(conn: &Connection, code: &str) -> Result<Option<String>> {
    conn.query_row("SELECT id FROM people WHERE recovery = ?1", [hash(code)], |r| r.get(0))
        .optional()
}

pub fn devices(conn: &Connection, person: &str, this: &str) -> Result<Vec<Device>> {
    conn.prepare(
        "SELECT id, device, seen_day FROM sessions WHERE person = ?1 ORDER BY seen_day DESC, id",
    )?
    .query_map([person], |r| {
        let id: String = r.get(0)?;
        Ok(Device { this: id == this, id, name: r.get(1)?, day: r.get(2)? })
    })?
    .collect()
}

pub fn end_session(conn: &Connection, person: &str, id: &str) -> Result<bool> {
    Ok(conn.execute("DELETE FROM sessions WHERE person = ?1 AND id = ?2", (person, id))? > 0)
}

// --- Friends ----------------------------------------------------------------------------------

/// A friend without their status and songs, and whether the reader may see the songs.
fn friend_row(r: &Row) -> Result<(Friend, bool)> {
    let (name, face) = seen_as(r, 1)?;
    let f = Friend { id: r.get(0)?, name, face, shows: r.get(6)?, ..Friend::default() };
    Ok((f, r.get(7)?))
}

const FRIEND: &str = "SELECT p.id, p.name, p.tint, p.cover, p.photo, p.hidden, mine.shows,
        theirs.shows AND p.sharing
    FROM friends mine
    JOIN people p ON p.id = mine.friend
    JOIN friends theirs ON theirs.person = mine.friend AND theirs.friend = mine.person
    WHERE mine.person = ?1";

pub fn friends(conn: &Connection, person: &str) -> Result<Vec<(Friend, bool)>> {
    conn.prepare_cached(&format!("{FRIEND} ORDER BY p.name COLLATE NOCASE"))?
        .query_map([person], friend_row)?
        .collect()
}

pub fn friend(conn: &Connection, person: &str, friend: &str) -> Result<Option<(Friend, bool)>> {
    conn.prepare_cached(&format!("{FRIEND} AND mine.friend = ?2"))?
        .query_row([person, friend], friend_row)
        .optional()
}

pub fn friend_ids(conn: &Connection, person: &str) -> Result<Vec<String>> {
    conn.prepare_cached("SELECT friend FROM friends WHERE person = ?1")?
        .query_map([person], |r| r.get(0))?
        .collect()
}

/// Who may see what `person` plays: nobody while they do not share. While they are invisible nothing
/// plays, as far as this server knows (`Live::set_mood`).
pub fn watchers(conn: &Connection, person: &str) -> Result<Vec<String>> {
    conn.prepare_cached(
        "SELECT f.friend FROM friends f JOIN people p ON p.id = f.person
         WHERE f.person = ?1 AND f.shows AND p.sharing",
    )?
    .query_map([person], |r| r.get(0))?
    .collect()
}

pub fn set_shows(conn: &Connection, person: &str, friend: &str, on: bool) -> Result<bool> {
    let n = conn.execute(
        "UPDATE friends SET shows = ?3 WHERE person = ?1 AND friend = ?2",
        params![person, friend, on],
    )?;
    Ok(n > 0)
}

/// Both rows, what waits between the two, and the link of `a`, whose doing it is: `b` may still have it.
pub fn unfriend(conn: &mut Connection, a: &str, b: &str) -> Result<bool> {
    let tx = conn.transaction()?;
    let either = "(person = ?1 AND friend = ?2) OR (person = ?2 AND friend = ?1)";
    let n = tx.execute(&format!("DELETE FROM friends WHERE {either}"), [a, b])?;
    tx.execute(
        "DELETE FROM items WHERE (person = ?1 AND sender = ?2) OR (person = ?2 AND sender = ?1)",
        [a, b],
    )?;
    if n > 0 {
        tx.execute("DELETE FROM links WHERE person = ?1", [a])?;
    }
    tx.commit()?;
    Ok(n > 0)
}

pub fn block(conn: &Connection, person: &str, other: &str) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO blocks (person, blocked) VALUES (?1, ?2)",
        [person, other],
    )?;
    Ok(())
}

pub fn unblock(conn: &Connection, person: &str, other: &str) -> Result<()> {
    conn.execute("DELETE FROM blocks WHERE person = ?1 AND blocked = ?2", [person, other])?;
    Ok(())
}

pub fn blocks(conn: &Connection, person: &str) -> Result<Vec<Blocked>> {
    conn.prepare(
        "SELECT p.id, p.name FROM blocks b JOIN people p ON p.id = b.blocked
         WHERE b.person = ?1 ORDER BY p.name COLLATE NOCASE",
    )?
    .query_map([person], |r| Ok(Blocked { id: r.get(0)?, name: r.get(1)? }))?
    .collect()
}

/// Returns whether this report hid the name and face.
pub fn report(conn: &Connection, person: &str, reporter: &str, now: i64) -> Result<bool> {
    conn.execute(
        "INSERT INTO reports (person, reporter, name, at)
         SELECT id, ?2, name, ?3 FROM people WHERE id = ?1
         ON CONFLICT(person, reporter) DO UPDATE SET name = excluded.name, at = excluded.at, live = 1",
        params![person, reporter, now],
    )?;
    let n: i64 =
        conn.query_row("SELECT COUNT(*) FROM reports WHERE person = ?1 AND live", [person], |r| {
            r.get(0)
        })?;
    // A person without a picture has only a name to hide.
    let all = "iif(photo IS NULL AND cover IS NULL, 1, 3)";
    let sql =
        format!("UPDATE people SET hidden = {all}, note = '' WHERE id = ?1 AND hidden <> {all}");
    Ok(n >= REPORTS_HIDE && conn.execute(&sql, [person])? > 0)
}

// --- Links ------------------------------------------------------------------------------------

/// The person's live link, made when they have none or `fresh` asks for another.
pub fn link(conn: &Connection, person: &str, fresh: bool, now: i64) -> Result<Link> {
    if !fresh {
        let live = conn
            .query_row(
                "SELECT code, expires, left_ FROM links WHERE person = ?1 AND expires > ?2 AND left_ > 0",
                params![person, now],
                |r| Ok(Link { code: r.get(0)?, expires_at: r.get(1)?, left: r.get(2)? }),
            )
            .optional()?;
        if let Some(l) = live {
            return Ok(l);
        }
    }
    let l = Link { code: new_code(10), expires_at: now + LINK_SECS, left: LINK_PEOPLE };
    conn.execute(
        "INSERT INTO links (code, person, expires, left_) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(person) DO UPDATE SET code = excluded.code, expires = excluded.expires,
            left_ = excluded.left_",
        params![l.code, person, l.expires_at, l.left],
    )?;
    Ok(l)
}

/// Whose link it is, as strangers see them. `None` once it ran out.
pub fn link_owner(
    conn: &Connection,
    code: &str,
    now: i64,
) -> Result<Option<(String, String, Face)>> {
    conn.query_row(
        "SELECT p.id, p.name, p.tint, p.cover, p.photo, p.hidden
         FROM links l JOIN people p ON p.id = l.person
         WHERE l.code = ?1 AND l.expires > ?2 AND l.left_ > 0",
        params![code, now],
        |r| {
            let (name, face) = seen_as(r, 1)?;
            Ok((r.get(0)?, name, face))
        },
    )
    .optional()
}

#[derive(Debug, PartialEq)]
pub enum Opened {
    /// Friends now, and what tells the link's owner so.
    Friends {
        owner: String,
        item: Item,
    },
    Gone,
    Own,
    Already,
    Full,
}

pub fn open_link(conn: &mut Connection, code: &str, who: &str, now: i64) -> Result<Opened> {
    let tx = conn.transaction()?;
    let Some((owner, ..)) = link_owner(&tx, code, now)? else { return Ok(Opened::Gone) };
    if owner == who {
        return Ok(Opened::Own);
    }
    if friend(&tx, who, &owner)?.is_some() {
        return Ok(Opened::Already);
    }
    let blocked: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM blocks WHERE person = ?1 AND blocked = ?2)",
        [&owner, who],
        |r| r.get(0),
    )?;
    if blocked {
        return Ok(Opened::Gone);
    }
    let count = |id: &str| -> Result<usize> {
        tx.query_row("SELECT COUNT(*) FROM friends WHERE person = ?1", [id], |r| r.get(0))
    };
    if count(&owner)?.max(count(who)?) >= friends_protocol::FRIENDS_MAX {
        return Ok(Opened::Full);
    }
    // Asking for someone back is what undoes having blocked them.
    unblock(&tx, who, &owner)?;
    for (a, b) in [(who, owner.as_str()), (owner.as_str(), who)] {
        tx.execute("INSERT INTO friends (person, friend) VALUES (?1, ?2)", [a, b])?;
    }
    tx.execute("UPDATE links SET left_ = left_ - 1 WHERE code = ?1", [code])?;
    let item = Item { from: who.into(), kind: ItemKind::Friend, at: now, ..Item::default() };
    let item = put_item(&tx, &owner, item)?;
    tx.commit()?;
    Ok(Opened::Friends { owner, item })
}

// --- What waits -------------------------------------------------------------------------------

fn kind_str(k: ItemKind) -> &'static str {
    match k {
        ItemKind::Song => "song",
        _ => "friend",
    }
}

/// Keep `item` for `person` under a new id. A song sent twice takes the first one's place.
pub fn put_item(conn: &Connection, person: &str, mut item: Item) -> Result<Item> {
    item.id = new_id();
    let video = item.track.as_ref().map(|t| t.id.clone());
    conn.execute(
        "DELETE FROM items WHERE person = ?1 AND sender = ?2 AND kind = ?3 AND video IS ?4",
        params![person, item.from, kind_str(item.kind), video],
    )?;
    conn.execute(
        "INSERT INTO items (id, person, sender, kind, video, track, at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            item.id,
            person,
            item.from,
            kind_str(item.kind),
            video,
            item.track.as_ref().map(|t| serde_json::to_string(t).unwrap_or_default()),
            item.at
        ],
    )?;
    Ok(item)
}

/// Newest first.
pub fn items(conn: &Connection, person: &str, now: i64) -> Result<Vec<Item>> {
    conn.prepare_cached(
        "SELECT id, sender, kind, track, at FROM items
         WHERE person = ?1 AND at > ?2 ORDER BY at DESC LIMIT 200",
    )?
    .query_map(params![person, now - ITEM_SECS], |r| {
        let track: Option<String> = r.get(3)?;
        let track = track.and_then(|t| serde_json::from_str::<Track>(&t).ok());
        let kind = match r.get::<_, String>(2)?.as_str() {
            "song" => ItemKind::Song,
            _ => ItemKind::Friend,
        };
        Ok(Item { id: r.get(0)?, from: r.get(1)?, kind, track, invite: None, at: r.get(4)? })
    })?
    .collect()
}

pub fn waiting_songs(conn: &Connection, person: &str, sender: &str) -> Result<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM items WHERE person = ?1 AND sender = ?2 AND kind = 'song'",
        [person, sender],
        |r| r.get(0),
    )
}

pub fn dismiss(conn: &Connection, person: &str, id: &str) -> Result<bool> {
    Ok(conn.execute("DELETE FROM items WHERE id = ?1 AND person = ?2", [id, person])? > 0)
}

/// Take back what `sender` sent. Returns who it waited for, if it still did.
pub fn unsend(conn: &Connection, sender: &str, id: &str) -> Result<Option<String>> {
    conn.query_row(
        "DELETE FROM items WHERE id = ?1 AND sender = ?2 AND kind <> 'friend' RETURNING person",
        [id, sender],
        |r| r.get(0),
    )
    .optional()
}

// --- Upkeep -----------------------------------------------------------------------------------

pub fn sweep(conn: &mut Connection, now: i64) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute("DELETE FROM links WHERE expires <= ?1 OR left_ <= 0", [now])?;
    tx.execute("DELETE FROM items WHERE at <= ?1", [now - ITEM_SECS])?;
    tx.execute("DELETE FROM reports WHERE at <= ?1", [now - REPORT_SECS])?;
    tx.execute("DELETE FROM sessions WHERE seen_day < ?1", [day(now) - UNSEEN_DAYS])?;
    tx.execute("DELETE FROM people WHERE seen_day < ?1", [day(now) - UNSEEN_DAYS])?;
    tx.commit()
}

/// A copy for the backups: without what waits for people, and without their pictures, which are most
/// of the file. After a restore those people show their first letter until they pick one again.
/// It is called `<to>.part` until both are out of it, so nothing under its own name ever had them.
pub fn backup(conn: &Connection, to: &str) -> std::result::Result<(), String> {
    let part = format!("{to}.part");
    let _ = std::fs::remove_file(&part);
    let clean = || {
        conn.execute("VACUUM INTO ?1", [&part])?;
        Connection::open(&part)?.execute_batch(
            "DELETE FROM items; DELETE FROM photos; UPDATE people SET photo = NULL; VACUUM;",
        )
    };
    let made = clean().map_err(|e| e.to_string());
    let made = made.and_then(|()| std::fs::rename(&part, to).map_err(|e| e.to_string()));
    if made.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    made
}
