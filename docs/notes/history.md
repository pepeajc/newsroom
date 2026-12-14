# Done log (phases 0–8)

History moved out of `docs/STATUS.md` on 2026-12-14, when STATUS started keeping only the last phases.
Newest work is at the bottom; `git log` has the full detail. ADRs are in `docs/decisions/`.

## Setup (phases 0–1)

- Plan v3 in `docs/PLAN.md` (v1 archived in `docs/archive/plan-v1-es.md`). ADRs 001–021.
- GPU + Ollama ready: kernel 7.0.0-44, NVIDIA 580.196.07, Ollama 0.40.21 detects the P1000 via cuda_v12
  (see `docs/notes/ollama.md`).
- Phase 0 benchmark (`docs/notes/benchmarks.md`, harness `scripts/bench/bench.py`): models chosen in ADR 005 —
  editor/verifier qwen3.5:4b, facts/writers gemma4 26B-A4B MoE (`gemma4-26b-a4b:q4km`, round 2); config updated.
  ADR 005 also amends PLAN §6 (structured subject/team/scope, deterministic dates, own-evidence numbers,
  sentence-level verifier, deterministic quote check).
- NBA source survey + selection in `docs/notes/sources-nba.md`.
- Rust toolchain installed for the user (`~/.cargo`, rustup stable, edition 2024). PATH not modified.
- Crate `newsroom` at repo root. CLI with all subcommands; implemented: `config check`, `write --show-prompt`, `fetch [--dry-run]`.
- `config.rs`: loads `global.toml` + every `config/areas/<id>/` (skips `_*`), strict TOML, cross-file validation.
- NBA area: 8 categories, 4 writers (recap, analyst, market, explainer), glossary, real sources.
- `_template` area, shared skills, `system_prompts/faithfulness_rules.md`, `kb/relations.toml`.

## Phase 2 — fetcher

- 5 active NBA sources (Mundo Deportivo, Marca, ESPN, Yahoo, Sports Illustrated; rejected ones with reasons in
  `docs/notes/sources-nba.md`) in `sources.toml`; optional `url_contains` filter for site-wide feeds.
- `src/fetcher/` (per-host rate limit, robots.txt, RSS/Atom/HTML listings, body extraction JSON-LD → selector →
  auto with embed stripping; ADR 006). `fetch --area nba --dry-run [--bodies N] [--full-body]` works on all 5.

## Phase 3 — persistence and dedup

- `src/db.rs` (SQLite `data/news.db`, PLAN §8 schema as migration 1, TEXT UTC timestamps) and `src/dedup.rs`
  (URL normalisation, title-token story grouping ±48 h; ADR 007). `fetch --area nba` stores new items as `new`,
  groups stories and prints multi-source groups; re-running is a no-op.
- First real run: 138 articles, 16 grouped, no wrong merges. ESPN filtered to `/nba/story/` (feed flips to
  Spanish, see notes).

## Phase 4 — prefilter and editor

- `src/prefilter.rs` (age, include/exclude words → `prefiltered_out` + `skip_reason`), `src/ollama.rs`
  (`/api/chat`, JSON Schema, explicit `num_ctx`, `think:false`, retries, timings), `src/editor.rs` +
  `system_prompts/editor.md` (one representative per story, others `grouped`; batched scoring/routing; writers
  clamped to routing; rumour policy + threshold → `discarded`; best `evaluated` → `approved` up to
  `max_stories_per_day` per local day). DB migration 2.
- First live run: 10 stories in 85 s, all valid JSON, 3 approved.
- Editor quality (ADR 008 follow-up): `[classification.descriptions]`, relevance rubric, format rules in
  `editor_instructions`; labelled set `tests/eval/nba/editor.toml` + `evaluate --labelled` → category 29→33/35,
  outcome 23→26/27 (`docs/notes/editor-eval.md`).

## Phase 5 — NBA knowledge base

- ADR 009 (Wikidata CC0 import; roster check against NBA.com only, ESPN dropped because the Disney terms forbid
  automated access). ADR 010 + `src/kb.rs`: strict cards, rules in `kb/relations.toml` (subject/object kinds,
  tense, exclusive groups), partial dates with `[since, until)`, Aho-Corasick alias index (all-caps terms
  case-sensitive, ambiguous aliases resolved by related mentions on the date), 1–2 hop temporal paths.
- 30 team cards (Wikidata ids, es/en aliases, ambiguous cities/codes/common-word nicknames, NBA.com `roster_url`)
  and 30 head-coach cards (names from NBA.com per ADR 009 amendment, rest from Wikidata; 9 without `since`).
- ADR 011 + ADR 009 amendment 2: `scripts/kb/nba_players.py` (NBA.com rosters + Wikidata identity joined on the
  NBA.com player id) → JSON; `kb import` creates cards, never edits existing ones, makes shared aliases
  ambiguous. 525 player cards imported; re-import is a no-op.
- ADR 012: `kb check-rosters` reads each team card's `roster_url`, extracts names as configured in
  `[kb.roster_check]`, matches them against cards and writes `kb/_proposals/<area>/rosters-<date>.md`
  (compare-only). First run: 30/30 pages, no differences.
- ADR 013: leftover ambiguous terms confirm each other in `AliasIndex::scan`; `fetch` groups stories in two
  tiers — title tokens (ADR 007), then KB entities (`kb::Tagger`, `dedup::same_event`: ≥ 2 shared teams or
  ≥ 3 shared entities, ±24 h). Replay of 236 real titles: 8 new merges, all right, 2 es↔en.
- ADR 013 amendment: a single-candidate team nickname ("Spurs") counts when the headline names another team
  unambiguously. Replay on 333 titles: 29 headlines gain the right second team, no wrong tag.

## Phase 6 — facts and writers

- ADR 014: `src/facts.rs` + `system_prompts/facts.md`: body of approved articles → `articles.body`, KB entity
  ids, facts model (JSON Schema), checks in code (literal evidence, numbers, attribution, quotes, plausible
  `event_date`) → `fact_sheets`. First live run: 275 s, 8 facts + 1 quote kept, 2 dropped.
- ADR 015: `src/kfacts.rs` adds `origin: "K"` facts (relation paths, own relations, dated card bullets valid on
  the event date) within `[kb]` budgets; no LLM.
- ADR 016: `write --area <id> [--writer] [--limit]`: routed writers per story, compact sheet view, drafts in
  `output/<area>/<date>/` with front matter, `drafts` row `pending`, state `written`. First live run: 4 drafts.

## Phase 7 — verifier

- ADR 017: Verification A (`src/verifier.rs`): numbers, quotes, proper nouns, rumour attribution; report,
  correction loop and the `--labelled` trap battery.
- ADR 018: Verification B (`src/verifier_b.rs`): sentence split, verifier-model verdicts, flag rules; prompt
  `system_prompts/verifier.md`.

## Phase 8 and post-8 — automation, cloud, dashboard

- ADR 019: `run [--area] [--dry-run]` (fetch → evaluate → facts → write → verify → publish per area + weekly
  roster check). Resumable through the DB states, failure isolation per stage/area, non-zero exit if a stage
  failed, LLM stages skipped when the backend does not answer. `src/output.rs` copies only `verified` drafts to
  `output/<area>/<date>/ready/` (+ `INDEX.md`). `kb proposals` lists reports. Units in `deploy/systemd/`
  (07:30 Europe/Madrid, `Persistent=true`).
- First live `run --area nba` (2026-12-12): all stages ok; 59 stories evaluated, 5 approved, 5 drafts all
  `verified`; 8 ready + 1 `needs_review`. Details in `docs/notes/first-live-run.md`.
- ADR 020 (cloud, opt-in): `src/cloud.rs` (OpenAI-compatible `/chat/completions`, inline `json_schema`,
  `reasoning_effort`, `usage.neurons`, 429/5xx retries), `src/llm.rs` (dispatch by `ModelSpec`),
  `src/envfile.rs`. `[models]` accepts a bare string (local) or `{ cloud = "<id>" }`. The trap battery
  saturates but on real drafts the cloud verifier caught 0/6 known errors against 3/6 for the local model, so
  defaults stay local (`docs/notes/cloud.md`).
- ADR 021: `serve [--port 8787]` dashboard — timer installed/active, schedule, next/last run, stages with
  models, counts, ready drafts, journal tail; Install/Enable/Disable/Run now/Stop. Loopback only, Host + Origin
  + token checks.
- 132 tests green (synthetic fixtures in `tests/fixtures/`, wiremock), clippy clean.
- Agent instructions work in Claude Code and opencode: `AGENTS.md` canonical, `CLAUDE.md` = `@AGENTS.md`,
  `.opencode/commands/` symlinks (ADR 004).
