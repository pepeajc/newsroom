# 026 — Private GitHub mirror of the local-only KB

- **Date:** 2026-12-15
- **Status:** accepted
- **Related:** ADR 011 (local-only KB), ADR 023 (weekly local backup)

## Context
The weekly local backup (ADR 023) protects against edits on the same disk but not against disk loss. The KB
contains only public sports data (NBA players, coaches, teams, executives: names, aliases, nationality, birth
dates, positions, Wikidata ids, roster URLs, dated relations and sourced facts) plus compare-only maintenance
reports in `_proposals/`; no credentials, no database, no drafts.

## Decision
- Create the **private** GitHub repo `pepeajc/newsroom-kb` and mirror the whole `kb/` tree there.
- `scripts/kb/push.sh [remote-url] [mirror-dir]` syncs `kb/` into `~/.local/share/newsroom-kb-mirror`
  (`rsync --delete`, excluding `.git/`), commits a dated snapshot when something changed and pushes `main`.
  The mirror has its own `.git`, outside the main repo, so `kb/nba/` stays git-ignored here (ADR 011).
- `newsroom-kb-backup.service` runs `backup.sh` (local week-old-rotated tarballs) and then `push.sh`. If the
  network or push fails, the local tarball already exists and the service is marked failed for visibility.
- The GitHub HTTPS remote uses the existing `gh` credential helper; no token is stored in the repo.

## Alternatives considered
- Push tarballs to git — binary history, no diffs, poor restore; rejected.
- Move `kb/nba/` into the main repo — breaks ADR 011 (local-only data) and mixes public config/code with data.
- External disk only — manual; the user preferred a private GitHub repo.

## Consequences
- Off-machine, diffable, restorable copy (`git clone`) refreshed weekly with the local backup.
- The repo history contains only the KB tree; secrets and pipeline databases never enter it.
- The default remote path is hard-coded to `pepeajc/newsroom-kb` (override with argument or `NEWSROOM_KB_REPO`).
