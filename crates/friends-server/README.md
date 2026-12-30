# limusic-friends

The server behind Friends in the app: who is friends with whom, what they play right now, and the
songs they send each other. The app works without it.

```bash
cargo run -p friends-server --bin limusic-friends -- admin new   # once: makes ./friends.db
cargo run -p friends-server --bin limusic-friends            # http://127.0.0.1:8082
cargo run -p friends-server --example bots -- <your code>    # five friends to try it with
cargo test -p friends-protocol -p friends-server
```

Point the app at it with `LIMUSIC_FRIENDS_SERVER=http://127.0.0.1:8082`.

**What is on disk:** a random id, the name, face (a 256 px JPEG at most), status and line someone chose, who is
friends with whom, and sent songs until they are dismissed or two weeks old. Keys and recovery codes
are hashes. **What is only in memory:** what people play, who is here, room invites, scrambled addresses for the
limits. **What is nowhere:** YouTube accounts, email addresses, a listening history, a log of requests.

- `src/api.rs`: every action, over HTTP with `Authorization: Bearer <key>`.
- `src/live.rs`: one WebSocket per app, and who hears what. `src/store.rs`: every query.
- `src/admin.rs`: `limusic-friends admin …`, run on the server.
- `deploy/`: the systemd units, the backups, and how to start and to restore (`deploy/README.md`).
  `MAX_ONLINE=0` keeps every app out until later (links, profiles and sending still answer);
  stopping the service is the off switch.

The messages are in `crates/friends-protocol`. A released app speaks them for as long as someone
runs it: add a field or a type, never change one.

An app that hears `signed_out` forgets its key. So the server says it only about a key nobody has: not when it is
full or switched off (`MAX_ONLINE=0`), not after a database error, and it does not start without its database.
