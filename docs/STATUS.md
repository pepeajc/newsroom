# Status

_Last updated: 2026-12-14_

## Current phase
**Phases 0–8: DONE** (the per-phase log moved to `docs/notes/history.md`). Phase 8 left only its two optional
items open (box scores as S source, semantic dedup); the post-8 cloud backend (ADR 020) exists as an opt-in.
The first live `run` happened on 2026-12-12; **the timer is still not installed** (units are in
`deploy/systemd/`, the dashboard installs them).

## Done (recent)
- Dashboard (ADR 021): `serve [--port 8787]` — timer state, schedule, next/last run, stages with models, counts,
  ready drafts, journal tail; Install/Enable/Disable/Run now/Stop. Loopback only, Host + Origin + token checks.
- First live `run --area nba` (2026-12-12): all stages ok; 59 stories evaluated, 5 approved, 5 drafts all
  `verified` (verify 59–306 s each); totals 8 ready + 1 `needs_review` (`docs/notes/first-live-run.md`).
- 132 tests green (synthetic fixtures in `tests/fixtures/`, wiremock), clippy clean.
- `README.md` rewritten (real requirements, pipeline commands, dashboard, scheduling, KB) — it had been frozen at
  Phase 1.
- Knowledge maintenance (ADR 022): `docs/README.md` index, `scripts/check.sh` (tests + clippy + config + docs) with a
  `pre-push` hook, `scripts/kb/backup.sh`, proposal-review convention (`docs/notes/kb-maintenance.md`); STATUS slimmed,
  phases 0–8 log in `docs/notes/history.md`.

## Next step
1. **Install the timer** (user): `./target/release/newsroom serve` → Install timer → Enable (units need
   `target/release/newsroom`, so `cargo build --release` after code changes); `loginctl enable-linger $USER` to run
   without a session. Watch 2–3 mornings (`journalctl --user -u newsroom.service`, the dashboard) before changing more.
2. **Verifier strictness on headlines/leads**: the only `needs_review` (market) comes from sentences that interpret the
   sheet. Try a writer rule "headline = `factual_headline` wording", measure with the trap battery + real drafts; the
   ensemble idea (ADR 005) and a better verifier prompt (cloud note: bigger models were *less* strict) come after.
3. **Back up the KB** (`kb/nba/`, local only, ADR 011): `scripts/kb/backup.sh` writes a dated tarball to
   `~/backups/`; decide whether it goes to a private repo.
4. Cloud for `facts` (ADR 020 / `docs/notes/cloud.md`), only if the ADR 005 fact-sheet caps hurt in real use.
5. Optional Phase 8 items (box scores as S source, semantic dedup), then Phase 9 (second area, `docs/notes/new-area.md`).
6. Known limits: stories already created are never merged with each other (ADR 013); title-case headlines skip the new
   nickname rule; re-check draft word ranges on live runs.

## Blockers / open questions
- Area KB data (`kb/nba/`, `kb/_proposals/nba/`) is local only (git-ignored, ADR 011); back it up
  (`scripts/kb/backup.sh`) or move it to a private repo. A fresh clone has no NBA cards.
- More sources (Fox Sports etc.): deferred by the user on 2026-12-07; current 5 sources are enough to start.
  Revisit after real use (see `docs/notes/sources-nba.md`).
- Cloud: `facts` is the next candidate (to drop the ADR 005 caps that exist because the local model
  truncates), not the verifier (measured worse: 0/6 vs 3/6, see `docs/notes/cloud.md`). The editor stays
  local (already 3/3 on format); writers unmeasured. Also open: per-source opt-out before sending a body to
  a third party.
