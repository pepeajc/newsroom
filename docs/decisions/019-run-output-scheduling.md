# 019 — `run`, publishable output and scheduling

Status: accepted (2026-12-11). Implements PLAN §10 Phase 8.

## Decision
- `run [--area <id>] [--dry-run]` (`main.rs::run_pipeline`, `src/pipeline.rs`): per active area runs the existing
  commands in order — fetch, evaluate, facts, write, verify, publish — then the weekly roster check when
  `[kb.roster_check]` is configured and the newest `kb/_proposals/<area>/rosters-<date>.md` is ≥ 7 days old.
- **Resumable without a new mechanism**: every stage already selects pending work from the DB state
  (`approved` → `has_facts` → `written` → draft `pending` → `verified`/`needs_review`), so a re-run after a crash, or a
  second run the same day, only does what is missing. `run` adds no state of its own.
- Failure isolation: a failing stage is reported and the next one still runs; one area never stops another. The
  process exits non-zero if any stage failed (so systemd shows `failed`) after printing the summary.
- Ollama is pinged once (`/api/tags`); if it is down the LLM stages (evaluate, facts, write, verify) are skipped and
  reported, fetch and publish still run.
- Summary per area: stage outcomes, article counts per state, draft counts per verification status.
- `--dry-run`: no network, no Ollama; prints what would run and the current counts.
- **Output policy** (`src/output.rs`): drafts keep being written to `output/<area>/<date>/` (work folder, with
  `.report.md`). `publish` copies only `verified` drafts to `output/<area>/<date>/ready/`, deletes copies of drafts
  that later stop being `verified`, and writes `INDEX.md` (ready / needs human review / not verified yet).
  `needs_review` drafts are never in `ready/`. Idempotent; runs at the end of every `run`.
- `kb proposals [--area]` lists the reports in `kb/_proposals/<area>/` newest first (reports themselves are written by
  `kb import` / `kb check-rosters`; nothing edits cards automatically).
- Scheduling: user units `deploy/systemd/newsroom.{service,timer}`, `OnCalendar=*-*-* 06:30:00 Europe/Madrid` (was 07:30 until 2026-12-20),
  `Persistent=true`, `TimeoutStartSec=6h`. Guide in `docs/notes/scheduling.md`.

## Consequences
- Stages re-open the DB and the Ollama client each time (cheap) and each builds its own tokio runtime; simple over fast.
- The same-day second `run` re-fetches the sources (rate-limited, dedup makes it a no-op for known items).
- Not done: box-score source and semantic dedup (optional items), verifier strictness on headlines/leads (open).

## Amendment (2026-12-23): two runs a day (07:00 and 15:00)

- Measured: the morning run takes 36–72 min (once 1 h 40); West Coast games end around 06:30–07:00 Madrid time.
- `newsroom.timer` runs at **07:00** (night's games and news, ready before the 09:00 digests) and at **15:00**
  (tonight's schedule for previews, plus fresh news; ready before the 17:00 previews digest). Both are full runs:
  the pipeline is idempotent per story, so the second run only adds what is new. `Persistent=true` kept.
- The dashboard lists every `OnCalendar` of a timer (`systemctl show` repeats `TimersCalendar`).

## Amendment (2026-12-23): `videos` stage

- A `videos` stage (ADR 033) runs after `verify` and before `publish`, for areas with `[youtube]` only: official
  channel uploads matched to the recent stories, so `publish`, the digests and `export.json` already see them. It
  needs no Ollama; without `YOUTUBE_API_KEY` it is skipped, not failed. Stage list: fetch, evaluate, facts, write,
  verify, videos, publish, rosters.

## Amendment (2026-12-24): 06:30 and a first pass
- The morning run starts at 06:30 and does the game chronicles first; deliver also runs at 10:30. See ADR 034.
