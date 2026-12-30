#!/bin/sh
# Bring the newest backup of limusic-friends to this computer, and keep a week of them. Not switched on by
# itself. Every hour from now on, as a timer of your own user:
#   ./pull-backups.sh on example-vps ~/Backups/limusic-friends
# Once, by hand:
#   ./pull-backups.sh example-vps ~/Backups/limusic-friends
set -eu
umask 077
[ "${1:-}" = on ] && { on=1; shift; }
[ $# = 2 ] || { sed -n '2,6p' "$0"; exit 2; }
host=$1
mkdir -p "$2"
to=$(cd "$2" && pwd)

if [ "${on:-}" ]; then
  me=$HOME/.local/bin/limusic-friends-pull units=$HOME/.config/systemd/user
  mkdir -p "$units"
  install -Dm755 "$0" "$me"
  printf '[Unit]\nDescription=Bring the newest Limusic Friends backup here\n\n[Service]\nType=oneshot\nExecStart="%s" "%s" "%s"\n' \
    "$me" "$host" "$to" >"$units/limusic-friends-pull.service"
  printf '[Unit]\nDescription=Bring the newest Limusic Friends backup here, every hour\n\n[Timer]\nOnCalendar=*:20\nPersistent=true\n\n[Install]\nWantedBy=timers.target\n' \
    >"$units/limusic-friends-pull.timer"
  systemctl --user daemon-reload
  exec systemctl --user enable --now limusic-friends-pull.timer
fi

# First, so that nothing stays longer than a week when the server is away.
find "$to" -name 'friends-*.db*' -mmin +10000 -delete
from=/var/lib/private/limusic-friends/backups
new=$(ssh -o BatchMode=yes "$host" sudo ls "$from" | grep -E '^friends-[0-9]{8}-[0-9]{6}\.db$' | sort | tail -n 1)
[ -n "$new" ] || { echo "no backup on $host" >&2; exit 1; }
[ -e "$to/$new" ] && exit 0
ssh -o BatchMode=yes "$host" sudo cat "$from/$new" >"$to/$new.part"
[ "$(head -c 15 "$to/$new.part")" = "SQLite format 3" ] || { echo "$new is not a database" >&2; exit 1; }
mv "$to/$new.part" "$to/$new"
