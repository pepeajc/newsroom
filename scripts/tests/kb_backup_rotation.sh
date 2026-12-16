#!/usr/bin/env bash
# Tests the rotation logic of scripts/kb/backup.sh without touching the repo's real backup directory (ADR 023).
# Run by scripts/check.sh.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# Case 1: explicit keep=2. Three older fakes + the new real tarball = 4 -> the two oldest are pruned;
# the newest fake and a non-backup file are kept.
d1="$tmp/keep2"
mkdir -p "$d1"
touch -d "2000-01-01 00:00:00" "$d1/newsroom-kb-2000-01-01-0000.tar.zst"
touch -d "2000-01-02 00:00:00" "$d1/newsroom-kb-2000-01-02-0000.tar.zst"
touch -d "2000-01-03 00:00:00" "$d1/newsroom-kb-2000-01-03-0000.tar.zst"
echo "not a backup" > "$d1/keepme.txt"
scripts/kb/backup.sh "$d1" 2 >/dev/null

count=$(find "$d1" -maxdepth 1 -type f -name 'newsroom-kb-*' | wc -l)
[ "$count" -eq 2 ] || { echo "keep=2: expected 2 tarballs, got $count" >&2; exit 1; }
[ ! -e "$d1/newsroom-kb-2000-01-01-0000.tar.zst" ] || { echo "keep=2: oldest fake not pruned" >&2; exit 1; }
[ ! -e "$d1/newsroom-kb-2000-01-02-0000.tar.zst" ] || { echo "keep=2: second oldest fake not pruned" >&2; exit 1; }
[ -e "$d1/newsroom-kb-2000-01-03-0000.tar.zst" ] || { echo "keep=2: newest fake was pruned" >&2; exit 1; }
[ -e "$d1/keepme.txt" ] || { echo "keep=2: non-backup file was pruned" >&2; exit 1; }
new=$(find "$d1" -maxdepth 1 -type f -name 'newsroom-kb-*' ! -name 'newsroom-kb-2000-*' | head -n1)
[ -n "$new" ] || { echo "keep=2: new backup tarball not found" >&2; exit 1; }
tar -tf "$new" >/dev/null || { echo "keep=2: new tarball is not readable" >&2; exit 1; }

# Case 2: default keep=8. Eight older fakes + new = 9 -> only the oldest fake is pruned.
d2="$tmp/default_keep"
mkdir -p "$d2"
for day in 01 02 03 04 05 06 07 08; do
  touch -d "2000-02-$day 00:00:00" "$d2/newsroom-kb-2000-02-$day-0000.tar.zst"
done
scripts/kb/backup.sh "$d2" >/dev/null

count=$(find "$d2" -maxdepth 1 -type f -name 'newsroom-kb-*' | wc -l)
[ "$count" -eq 8 ] || { echo "default keep: expected 8 tarballs, got $count" >&2; exit 1; }
[ ! -e "$d2/newsroom-kb-2000-02-01-0000.tar.zst" ] || { echo "default keep: oldest fake not pruned" >&2; exit 1; }
[ -e "$d2/newsroom-kb-2000-02-02-0000.tar.zst" ] || { echo "default keep: second oldest fake was pruned" >&2; exit 1; }

echo "backup rotation: OK"
