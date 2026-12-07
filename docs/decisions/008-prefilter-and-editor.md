# 008 — Prefilter and editor agent

- **Date:** 2026-12-07
- **Status:** accepted

## Context
Phase 4 turns stored `new` articles into a short daily list of approved stories. The editor runs on a
4B model (ADR 005): fast and reliable at JSON, but not a careful judge. Several outlets often carry the
same story (ADR 007), and the daily cap (`max_stories_per_day`) must not depend on the model.

## Decision
- **Prefilter first, deterministic** (`src/prefilter.rs`): drop articles older than `max_age_hours`
  (published date, else fetch date), with an `exclude_words` match, or without any `include_words` match
  (when the list is set). Words match as whole words or phrases, case- and accent-insensitive, in title
  and summary. Dropped → `prefiltered_out` + `skip_reason`. Per-source volume is already capped by
  `max_items` at fetch time, so there is no extra per-source limit.
- **One evaluation per story.** Representative article = longest feed summary (then oldest). Its other
  articles become state `grouped` (new state); the prompt lists their outlets as "Also reported by", a
  relevance signal. Articles that join an already judged story later are `grouped` too (no re-evaluation).
- **Batched JSON Schema call** (`src/ollama.rs`, `src/editor.rs`): `editor_batch_size` items per request,
  ids as an integer enum, categories and writers as enums, `rumour ∈ none|attributed|unattributed`,
  temperature 0, `think: false`. Items missing or invalid in the batch answer are retried alone once;
  still failing → stay `new` for the next run.
- **The model proposes, code decides.** Writers are clamped to the category's routing (if none are left,
  the category's first writer); `discard`, rumours against the area's `rumours` policy and scores below
  `relevance_threshold` → `discarded` + `skip_reason`. The rest → `evaluated` (waiting for a slot).
- **Daily selection** at the end of each run: best `evaluated` stories (score, then newest) still within
  `max_age_hours` are `approved` until the local day's `max_stories_per_day` is used (`approved_at`).
- Prompt in `system_prompts/editor.md`, filled from area config only (no area names in code).
  `prompt_version` = FNV hash of the filled prompt, so evaluations trace back to the exact prompt.
- Migration 2: `articles.skip_reason`, `evaluations.rumour`, `evaluations.approved_at`.

## Alternatives considered
- Evaluate every article: wastes model time on duplicates and splits the cap across copies of one story.
- Let the model pick approvals / enforce the cap: not reproducible, and a 4B model ranks poorly across batches.
- Re-evaluate a story when a new outlet joins: better signal, but more calls; revisit with real use.

## Consequences
- First live run (10 stories, qwen3.5:4b on the P1000): one batch of 10 in 85 s (~11 tok/s output);
  all answers valid; prefilter dropped 81 of 180 (75 by age). ~100 stories/day ≈ 15 min.
- Selection is greedy per run: a manual `evaluate` early in the day can fill slots that a later, better
  story would have won. The daily `run` (Phase 8) evaluates once per day, so this is acceptable for now.
- Category quality is the weak point (a donation filed as `records`, a gossip item scored 8). Follow-up:
  short per-category descriptions in `area.toml` and a small labelled set to tune the prompt.

## Follow-up (2026-12-07): editor quality
- `[classification.descriptions]` (optional, keys validated against `categories`) renders as
  "- cat: description" in the prompt; descriptions say what does NOT belong (donations are not `records`,
  mock drafts are not `draft`).
- Generic relevance rubric in `system_prompts/editor.md` (9-10 / 7-8 / 4-6 / 0-3, "score the news, not the
  topic"); area-specific format rules (winners/losers, grades, landing spots… ≤ 5) in `editor_instructions`.
- Labelled set `tests/eval/nba/editor.toml` (35 real items), run with
  `evaluate --area nba --labelled FILE`. Before → after: category 29/35 → 33/35, outcome 23/27 → 26/27
  (~310 s). Details in `docs/notes/editor-eval.md`.
