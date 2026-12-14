#!/usr/bin/env bash
# Back up the local-only knowledge base (git-ignored, ADR 011). See docs/notes/kb-maintenance.md.
#   scripts/kb/backup.sh [destination-dir]      default: ~/backups
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

dest=${1:-$HOME/backups}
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
