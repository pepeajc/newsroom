# 022 — Documentation upkeep: index, drift checks, KB backup

Status: accepted (2026-12-14). Extends ADR 004 (agent docs) and ADR 011 (local-only KB).

## Context
After Phase 8 the repo had 21 ADRs and 12 notes but no index; `README.md` had been frozen at Phase 1 for eight
phases because `/wrap-up` never touched it; `PLAN.md` §10 had finished items unticked; a stale `filestructure.txt`
and two `.playwright-mcp` console logs were committed; `cargo test`/`clippy` ran only if someone remembered; the
585-card KB (git-ignored, ADR 011) had no backup and its `_proposals/` reports accumulated with no "reviewed" state.

## Decision
- `docs/README.md` is the index of every document under `docs/`. `scripts/check_docs.py` (stdlib) fails on a broken
  relative link, a doc not linked from the index, a gap or duplicate in ADR numbering, or a `cargo run -- <cmd>` /
  `newsroom <cmd>` in `README.md`/`AGENTS.md` that is not a real subcommand (parsed from `src/main.rs`).
- `scripts/check.sh` runs tests, `clippy --all-targets -D warnings`, `config check`, the doc checks and the script
  tests (`scripts/tests/kb_backup_rotation.sh`). `.githooks/` (`core.hooksPath`) runs it on `pre-push`; `/wrap-up`
  runs it before proposing a commit.
- `/wrap-up` now also updates `README.md` when the launch flow or user-facing commands change, ticks `PLAN.md` §10 and
  marks a finished phase note `Status: CLOSED`. `STATUS.md` keeps recent work; the log of phases 0–8 lives in
  `docs/notes/history.md`.
- `scripts/kb/backup.sh` writes a dated tarball of `kb/` (zstd, gzip fallback) outside the repo. Reviewed reports are
  moved to `kb/_proposals/<area>/done/`, which `kb proposals` does not list (it only reads the top level).
- Junk is untracked and ignored (`.playwright-mcp/`); `filestructure.txt` is gone (the tree is in `AGENTS.md`).

## Alternatives considered
- GitHub Actions CI: the repo is personal and not on a shared runner; a local hook is one line and can move to CI.
- Renaming reviewed reports with a `-reviewed` suffix: `kb proposals` lists every `.md`, so a subfolder avoids a code
  change and keeps history.
- Auto-updating README from `--help`: brittle output, and README is prose with intent, not a command dump.

## Consequences
- A push costs one check run (clippy cold is the slow part); `git push --no-verify` is the documented escape hatch.
- The checks catch structure and drift, not truth: STATUS/PLAN still need a human to keep them honest.
- The KB backup started manual (not part of the pipeline timer); ADR 023 schedules it weekly via its own timer.
