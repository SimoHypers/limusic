# Running limusic-friends

The units carry their own install line at the top. Everything below is run on the server.

`admin` needs the service's own user, because the folder belongs to it:

```bash
friends() {
  sudo systemd-run --quiet --pipe --wait -p User=limusic-friends -p DynamicUser=yes \
    -p StateDirectory=limusic-friends -p UMask=0077 -E DB_PATH=/var/lib/limusic-friends/friends.db \
    /usr/local/bin/limusic-friends admin "$@"
}
```

## The first start

```bash
friends new                                   # makes the database. Never needed again
sudo systemctl enable --now limusic-friends limusic-friends-backup.timer
friends stats
```

The server does not start without its database. On an empty one it would know nobody and sign everyone out.

## Backups

Every hour into `/var/lib/limusic-friends/backups`, kept for a week. They are on the same machine as the database.
`pull-backups.sh` brings the newest one to another computer every hour and keeps a week there too. To switch it on,
on that computer (`example-vps` is a host out of your `~/.ssh/config` whose user has sudo without a password):

```bash
./pull-backups.sh on example-vps ~/Backups/limusic-friends
```

and off with `systemctl --user disable --now limusic-friends-pull.timer`. Keep a week, not longer: the privacy
page says that a deleted profile is in no backup after that.

## Putting a backup back

A backup is up to an hour old, and everything since is undone: new profiles and friends are missing, and whoever
was removed, blocked, signed out or deleted since then is back.

```bash
d=/var/lib/private/limusic-friends
sudo systemctl stop limusic-friends limusic-friends-backup.timer
sudo mkdir -m 700 $d/broken && sudo sh -c "mv $d/friends.db* $d/broken/"   # the -wal and -shm files too
sudo ls $d/backups                                                       # pick one
sudo cp $d/backups/friends-<which>.db $d/friends.db
sudo chown --reference=$d/backups $d/friends.db && sudo chmod 600 $d/friends.db
friends stats                                                            # plausible? then go on
```

If the old file can still be read, delete again who deleted their profile since. This prints their ids:

```bash
sudo python3 - <<'EOF'
import sqlite3
d = "/var/lib/private/limusic-friends/"
ids = lambda f: {r[0] for r in sqlite3.connect(f"file:{d}{f}?mode=ro", uri=True).execute("SELECT id FROM people")}
print(*sorted(ids("friends.db") - ids("broken/friends.db")), sep="\n")
EOF
friends delete <id>
```

Then:

```bash
sudo systemctl start limusic-friends limusic-friends-backup.timer
sudo journalctl -u limusic-friends -n 20
sudo rm -r /var/lib/private/limusic-friends/broken    # within a week: it holds pictures and sent songs
```

Tell people, in plain words: from when the copy is, that whoever they removed or blocked since then has to be
removed again, that uploaded pictures have to be picked again, and that a recovery code made since then does not
work. Whoever joined since then starts over: their app says that it was signed out, and "Sign in again" fails.
