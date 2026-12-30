//! `limusic-friends admin …`, run on the server beside the running program. It prints totals and
//! reported names, never who is friends with whom.

use rusqlite::{Connection, Result};

use crate::{now_secs, store, Config};

pub const USAGE: &str = "usage: limusic-friends [admin new|stats|reports|photo <id> <file>|clear <id>|delete <id>|backup <file>|wipe --yes]
  new            make the database, before the first start ever
  stats          totals
  reports        names and pictures people reported, newest first
  photo          write someone's picture to a file, to look at a report
  clear          take away someone's name, picture and cover; they pick new ones
  delete         remove someone and everything about them
  backup         a copy without sent songs and pictures
  wipe           delete every row of every table
Friends' apps show a change made here the next time they connect.";

pub fn run(cfg: &Config, args: &[String]) -> std::result::Result<(), String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if args == ["new"] {
        return store::create(&cfg.db_path).map(|_| println!("done")).map_err(|e| e.to_string());
    }
    let conn = store::open(&cfg.db_path)?;
    if let ["backup", file] = args[..] {
        return store::backup(&conn, file).map(|()| println!("done"));
    }
    act(&conn, &args).map_err(|e| e.to_string())?.map(|out| print!("{out}")).ok_or(USAGE.into())
}

pub fn act(conn: &Connection, args: &[&str]) -> Result<Option<String>> {
    let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0));
    let done = |ok: bool| if ok { "done\n" } else { "nobody has that id\n" }.to_string();
    Ok(Some(match args {
        ["stats"] => {
            let today = now_secs() / store::DAY;
            let rows = [
                ("people", "SELECT COUNT(*) FROM people".to_string()),
                ("  with a friend", "SELECT COUNT(DISTINCT person) FROM friends".into()),
                ("  here today", format!("SELECT COUNT(*) FROM people WHERE seen_day >= {today}")),
                (
                    "  here this week",
                    format!("SELECT COUNT(*) FROM people WHERE seen_day > {today} - 7"),
                ),
                ("  with a picture", "SELECT COUNT(*) FROM photos".into()),
                ("  not sharing", "SELECT COUNT(*) FROM people WHERE NOT sharing".into()),
                ("friendships", "SELECT COUNT(*) / 2 FROM friends".into()),
                ("songs waiting", "SELECT COUNT(*) FROM items WHERE kind = 'song'".into()),
                ("reports", "SELECT COUNT(*) FROM reports WHERE live".into()),
                ("pictures, KB", "SELECT COALESCE(SUM(LENGTH(jpeg)), 0) / 1024 FROM photos".into()),
            ];
            let mut out = String::new();
            for (name, sql) in rows {
                out += &format!("{name:<18}{}\n", count(&sql)?);
            }
            out
        }
        ["reports"] => {
            let mut q = conn.prepare(
                "SELECT r.person, p.name, GROUP_CONCAT(DISTINCT r.name), COUNT(*), p.photo IS NOT NULL, p.hidden
                 FROM reports r JOIN people p ON p.id = r.person WHERE r.live
                 GROUP BY r.person ORDER BY MAX(r.at) DESC",
            )?;
            let rows = q.query_map([], |r| {
                Ok(format!(
                    "{}  {} report(s)  now {:?}, reported as {:?}{}{}\n",
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    if r.get(4)? { ", has a picture" } else { "" },
                    if r.get(5)? { ", hidden" } else { "" },
                ))
            })?;
            let out = rows.collect::<Result<String>>()?;
            if out.is_empty() {
                "none\n".into()
            } else {
                out
            }
        }
        ["photo", id, file] => {
            let photo = store::me(conn, id)?.face.photo;
            match photo.map(|p| store::photo(conn, &p)).transpose()?.flatten() {
                Some(jpeg) => match std::fs::write(file, jpeg) {
                    Ok(()) => "done\n".into(),
                    Err(e) => format!("{file}: {e}\n"),
                },
                None => "no picture\n".into(),
            }
        }
        ["clear", id] => {
            store::set_name(conn, id, "Friend")?;
            store::set_face(conn, id, &Default::default())?;
            done(store::me(conn, id).is_ok())
        }
        ["delete", id] => done(store::delete_person(conn, id)?),
        ["wipe", "--yes"] => {
            conn.execute_batch("DELETE FROM people; VACUUM;")?;
            "done\n".into()
        }
        _ => return Ok(None),
    }))
}
