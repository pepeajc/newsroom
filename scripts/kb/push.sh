#!/usr/bin/env bash
# Mirror the local-only knowledge base (the whole `kb/` tree) to a private git repo (ADR 026).
#   scripts/kb/push.sh [remote-url]      default: https://github.com/pepeajc/newsroom-kb.git
# The working clone lives outside the main repo (its own .git), so kb/nba stays git-ignored here.
# Env overrides: NEWSROOM_KB_REPO (remote URL), NEWSROOM_KB_MIRROR (mirror directory).
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

remote=${1:-${NEWSROOM_KB_REPO:-https://github.com/pepeajc/newsroom-kb.git}}
mirror=${NEWSROOM_KB_MIRROR:-$HOME/.local/share/newsroom-kb-mirror}

if [ ! -d kb ]; then
  echo "kb mirror: no kb/ directory here ($(pwd))" >&2
  exit 1
fi

mkdir -p "$mirror"
if [ ! -d "$mirror/.git" ]; then
  git -C "$mirror" init -b main >/dev/null
fi
if ! git -C "$mirror" remote get-url origin >/dev/null 2>&1; then
  git -C "$mirror" remote add origin "$remote"
fi

# Copy cards, relations, proposals and area folders; never touch the mirror's .git.
rsync -a --delete --exclude '.git/' kb/ "$mirror/"

git -C "$mirror" add -A
if git -C "$mirror" diff --cached --quiet; then
  echo "kb mirror: no changes"
else
  git -C "$mirror" commit -q -m "KB snapshot $(date +%F-%H%M)"
  echo "kb mirror: committed $(git -C "$mirror" rev-parse --short HEAD)"
fi
git -C "$mirror" push -q -u origin main
echo "kb mirror: pushed main to $remote"
