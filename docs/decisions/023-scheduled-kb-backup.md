# 023 — Scheduled local KB backup with rotation

- **Date:** 2026-12-15
- **Status:** accepted

## Context
The area KB (`kb/<area>/`, ~589 cards for the NBA) is local only and git-ignored (ADR 011), so it cannot be rebuilt
from a fresh clone. ADR 022 added `scripts/kb/backup.sh` as a manual command and left its cadence open; the user
decided on 2026-12-15 to automate it locally.

## Decision
- A weekly user timer (`deploy/systemd/newsroom-kb-backup.{service,timer}`) runs `scripts/kb/backup.sh` on Sundays
  at 09:00 Europe/Madrid with `Persistent=true`, writing to `~/backups/` (`newsroom-kb-<date>-<time>.tar.zst`).
- `scripts/kb/backup.sh` keeps the newest 8 tarballs by default (second argument or `KEEP` overrides) and prunes
  only its own `newsroom-kb-*.tar.{zst,gz}` files beyond that count.
- The tarballs stay local and outside git; off-machine copies / a private repo remain a separate option.

## Alternatives considered
- Crontab — systemd user units match the existing `newsroom.timer` (ADR 019/021), are visible in `journalctl` and
  need no cron daemon.
- Private repo now — deferred: the user chose local weekly backups first; the script accepts any destination
  directory, so pointing it at a private repo or external disk later is a unit `ExecStart` change.
- Backing up inside the daily pipeline — a failed/slow pipeline stage should not decide whether KB data is
  protected; a separate timer is independent of Ollama and the scrapers.

## Consequences
- Weekly protection against accidental edits/deletions in `kb/`; the last 8 weeks are kept.
- Backups did not survive disk loss until an off-machine destination was chosen; ADR 026 adds a private GitHub mirror.
- A single weekly tarball is enough for a KB of this size; rotation prevents unbounded growth in `~/backups/`.
