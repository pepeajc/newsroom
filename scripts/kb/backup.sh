#!/usr/bin/env bash
# Back up the local-only knowledge base (git-ignored, ADR 011). See docs/notes/kb-maintenance.md.
#   scripts/kb/backup.sh [destination-dir] [keep]   default: ~/backups, keep 8 newest tarballs
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

dest=${1:-$HOME/backups}
keep=${2:-${KEEP:-8}}
mkdir -p "$dest"
stamp=$(date +%F-%H%M)
base="$dest/newsroom-kb-$stamp.tar"

if [ ! -d kb ]; then
  echo "backup: no kb/ directory here ($(pwd))" >&2
  exit 1
fi

if command -v zstd >/dev/null 2>&1; then
  out="$base.zst"
  tar -cf - kb | zstd -q -19 -o "$out"
else
  out="$base.gz"
  tar -czf "$out" kb
fi

cards=$(find kb -name '*.md' | wc -l)
echo "backup: $cards cards -> $out"
ls -lh "$out" | awk '{print "backup: size", $5}'

# Rotation: keep the newest `keep` tarballs, delete older ones we created (ADR 023).
shopt -s nullglob
tarballs=("$dest"/newsroom-kb-*.tar.zst "$dest"/newsroom-kb-*.tar.gz)
if [ "${#tarballs[@]}" -gt "$keep" ]; then
  mapfile -t sorted < <(ls -1t -- "${tarballs[@]}")
  for old in "${sorted[@]:$keep}"; do
    rm -f -- "$old"
    echo "backup: pruned $old"
  done
fi
