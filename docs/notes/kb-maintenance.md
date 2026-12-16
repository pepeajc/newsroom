# Maintaining the knowledge base

The area KB (`kb/<area>/`, ~585 cards for the NBA) is **local only**: it is git-ignored (ADR 011) and created by
import, so a fresh clone has no cards. It is the part of the project that cannot be regenerated without work, so
treat it as data.

## Backup

```bash
scripts/kb/backup.sh                 # → ~/backups/newsroom-kb-<date>-<time>.tar.zst (keeps newest 8)
scripts/kb/backup.sh /mnt/usb/kb     # or any destination directory
scripts/kb/backup.sh ~/backups 12    # override how many tarballs are kept
```

The script archives the whole `kb/` tree (cards for every area, `relations.toml`, `_proposals/`), so one file
restores everything with `tar -xf`. Uses zstd when it is installed, gzip otherwise. It prunes only its own
`newsroom-kb-*.tar.{zst,gz}` files beyond the keep count (covered by `scripts/tests/kb_backup_rotation.sh` in
`scripts/check.sh`).

A weekly user timer (`newsroom-kb-backup.timer`, Sundays 09:00 Europe/Madrid, `Persistent=true`, ADR 023) runs the
backup automatically and mirrors `kb/` to the private GitHub repo `pepeajc/newsroom-kb` (ADR 026):

```bash
cp deploy/systemd/newsroom-kb-backup.{service,timer} ~/.config/systemd/user/
systemctl --user daemon-reload && systemctl --user enable --now newsroom-kb-backup.timer
systemctl --user list-timers newsroom-kb-backup.timer
scripts/kb/push.sh                   # manual mirror now (clonable at ~/.local/share/newsroom-kb-mirror)
```

`newsroom-kb-backup.service` runs `scripts/kb/backup.sh` (local tarball, newest 8 kept) and then
`scripts/kb/push.sh` (rsync into `~/.local/share/newsroom-kb-mirror`, commit only if changed, push `main`). If the
push fails, the local tarball already exists and the unit shows failed. The mirror is private and contains only the
`kb/` tree (cards, relations, proposals): no credentials, database or drafts. Restore with `git clone` or `tar -xf`.

## Proposals: review, then file them

`kb check-rosters` and `kb import` never edit cards; they write reports to `kb/_proposals/<area>/`. `kb proposals`
lists whatever is still in that folder, newest first.

After reading a report, move it out of the way but keep it:

```bash
mkdir -p kb/_proposals/nba/done
mv kb/_proposals/nba/rosters-2026-12-08.md kb/_proposals/nba/done/
```

Anything in `done/` is considered reviewed (the lister only reads the top level). If the report asks for a card
change, do it by hand and note the date in the card's `## Facts` bullet with `[source: … checked YYYY-MM-DD]` and
bump `updated` in the front matter — never let the agents write cards.

## Cadence

- **Rosters**: weekly (the `run` pipeline triggers it on its own schedule, ADR 019). Review the report the same
  week; a stale player card is the most likely cause of a wrong draft fact.
- **New players** (draft, trade, call-up): re-run `scripts/kb/nba_players.py` then `kb import` after the roster
  check flags a missing card. Import never duplicates or overwrites.
- **After an import or a hand edit**: `cargo run -- kb validate --area nba` must be clean before the next `run`.
- **Before deleting anything**: back up first; `kb validate` catches broken relations, not missing cards.

See ADR 011 (import contract), ADR 012 (roster check) and ADR 010 (card format and matching).
