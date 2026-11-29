#!/usr/bin/env bash
# Linux: total PSS of Limusic and every process it started. Run while the app is open.
root=$(pgrep -o -x limusic-app) || { echo "limusic-app is not running" >&2; exit 1; }
tree() { echo "$1"; for c in $(pgrep -P "$1"); do tree "$c"; done; }
total=0
for p in $(tree "$root"); do
  kb=$(awk '/^Pss:/{print $2}' "/proc/$p/smaps_rollup" 2>/dev/null)
  [ -n "$kb" ] || continue
  printf '%8d MiB  %s\n' $((kb / 1024)) "$(cat /proc/$p/comm)"
  total=$((total + kb))
done
printf '%8d MiB  total\n' $((total / 1024))
