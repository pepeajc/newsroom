# Status

_Last updated: 2026-12-07_

## Current phase
**Phases 0–4 (prefilter + editor agent) + editor quality pass: DONE.** Next: Phase 5 (NBA knowledge base).

## Done
- Plan v3 in `docs/PLAN.md` (v1 archived in `docs/archive/plan-v1-es.md`). ADRs 001–008.
- GPU + Ollama ready: kernel 7.0.0-44, NVIDIA 580.196.07, Ollama 0.40.21 detects the P1000 via cuda_v12
  (see `docs/notes/ollama.md`).
- Phase 0 benchmark (`docs/notes/benchmarks.md`, harness `scripts/bench/bench.py`): models chosen in ADR 005 —
  editor/verifier qwen3.5:4b, facts/writers gemma4 26B-A4B MoE (`gemma4-26b-a4b:q4km`, round 2); config updated. ADR 005 also amends PLAN §6 (structured
  subject/team/scope, deterministic dates, own-evidence numbers, sentence-level verifier, deterministic quote check).
- NBA source survey + selection in `docs/notes/sources-nba.md`.
- Rust toolchain installed for the user (`~/.cargo`, rustup stable, edition 2024). PATH not modified.
- Crate `newsroom` at repo root. CLI with all subcommands; implemented: `config check`, `write --show-prompt`, `fetch [--dry-run]`.
- `config.rs`: loads `global.toml` + every `config/areas/<id>/` (skips `_*`), strict TOML, cross-file validation.
- NBA area: 8 categories, 4 writers (recap, analyst, market, explainer), glossary, real sources (see Phase 2 below).
- `_template` area, shared skills, `system_prompts/faithfulness_rules.md`, `kb/relations.toml`.
- Phase 2: 5 active NBA sources (Mundo Deportivo, Marca, ESPN, Yahoo, Sports Illustrated; rejected ones with
  reasons in `docs/notes/sources-nba.md`) in `sources.toml`; optional `url_contains` filter for site-wide feeds;
  `src/fetcher/` (per-host rate limit, robots.txt, RSS/Atom/HTML listings, body extraction JSON-LD → selector →
  auto with embed stripping; ADR 006). `fetch --area nba --dry-run [--bodies N] [--full-body]` works on all 5.
- Phase 3: `src/db.rs` (SQLite `data/news.db`, PLAN §8 schema as migration 1, TEXT UTC timestamps) and
  `src/dedup.rs` (URL normalisation, title-token story grouping ±48 h; ADR 007). `fetch --area nba` stores new
  items as `new`, groups stories and prints multi-source groups; re-running is a no-op. First real run:
  138 articles, 16 grouped, no wrong merges. ESPN filtered to `/nba/story/` (feed flips to Spanish, see notes).
- Phase 4 (ADR 008): `src/prefilter.rs` (age, include/exclude words → `prefiltered_out` + `skip_reason`),
  `src/ollama.rs` (`/api/chat`, JSON Schema, explicit `num_ctx`, `think:false`, retries, timings),
  `src/editor.rs` + `system_prompts/editor.md` (one representative per story, others `grouped`; batched
  scoring/routing; writers clamped to routing; rumour policy + threshold → `discarded`; best `evaluated` →
  `approved` up to `max_stories_per_day` per local day). DB migration 2. `evaluate --area nba [--limit N]`.
  First live run: 10 stories in 85 s, all valid JSON, 3 approved (data/news.db now holds them).
- Editor quality (ADR 008 follow-up): `[classification.descriptions]`, relevance rubric, format rules in
  `editor_instructions`; labelled set `tests/eval/nba/editor.toml` + `evaluate --labelled` → category 29→33/35,
  outcome 23→26/27 (`docs/notes/editor-eval.md`).
- 51 tests green (synthetic fixtures in `tests/fixtures/fetcher/`, wiremock), clippy clean.
- Agent instructions work in Claude Code and opencode: `AGENTS.md` canonical, `CLAUDE.md` = `@AGENTS.md`, `.opencode/commands/` symlinks (ADR 004).

## Next step
1. Phase 5 (NBA KB): follow `docs/notes/phase5-plan.md` step by step. Start with step 1 (terms of use of
   NBA.com / ESPN, Wikidata policy) and ADR 009. Sources agreed: Wikidata for import, NBA.com (fallback ESPN)
   for compare-only roster validation.
2. Phase 6 follow-ups from ADR 005: drafts run short of `word_range` (adjust prompt or ranges);
   add `subject`/`team`/`scope` to the fact schema.

## Blockers / open questions
- More sources (Fox Sports etc.): deferred by the user on 2026-12-07; current 5 sources are enough to start.
  Revisit after real use (see `docs/notes/sources-nba.md`).
- KB sources agreed (2026-12-07, see `docs/notes/phase5-plan.md`); terms of use still to be read before ADR 009.
