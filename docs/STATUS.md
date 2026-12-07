# Status

_Last updated: 2026-12-07_

## Current phase
**Phases 0, 1 and 2 (fetcher): DONE.** Next: Phase 3 (SQLite persistence + dedup).

## Done
- Plan v3 in `docs/PLAN.md` (v1 archived in `docs/archive/plan-v1-es.md`). ADRs 001–006.
- GPU + Ollama ready: kernel 7.0.0-44, NVIDIA 580.196.07, Ollama 0.40.21 detects the P1000 via cuda_v12
  (see `docs/notes/ollama.md`).
- Phase 0 benchmark (`docs/notes/benchmarks.md`, harness `scripts/bench/bench.py`): models chosen in ADR 005 —
  editor/verifier qwen3.5:4b, facts/writers gemma4 26B-A4B MoE (`gemma4-26b-a4b:q4km`, round 2); config updated. ADR 005 also amends PLAN §6 (structured
  subject/team/scope, deterministic dates, own-evidence numbers, sentence-level verifier, deterministic quote check).
- NBA source survey + selection in `docs/notes/sources-nba.md`.
- Rust toolchain installed for the user (`~/.cargo`, rustup stable, edition 2024). PATH not modified.
- Crate `newsroom` at repo root. CLI with all subcommands; implemented: `config check`, `write --show-prompt`, `fetch --dry-run`.
- `config.rs`: loads `global.toml` + every `config/areas/<id>/` (skips `_*`), strict TOML, cross-file validation.
- NBA area: 8 categories, 4 writers (recap, analyst, market, explainer), glossary, real sources (see Phase 2 below).
- `_template` area, shared skills, `system_prompts/faithfulness_rules.md`, `kb/relations.toml`.
- Phase 2: 4 active NBA sources (Mundo Deportivo, Marca, ESPN, Yahoo; AS rejected) in `sources.toml`;
  `src/fetcher/` (per-host rate limit, robots.txt, RSS/Atom/HTML listings, body extraction JSON-LD → selector →
  auto with embed stripping; ADR 006). `fetch --area nba --dry-run [--bodies N] [--full-body]` works on all 4.
- 29 tests green (synthetic fixtures in `tests/fixtures/fetcher/`, wiremock), clippy clean.
- Agent instructions work in Claude Code and opencode: `AGENTS.md` canonical, `CLAUDE.md` = `@AGENTS.md`, `.opencode/commands/` symlinks (ADR 004).

## Next step
1. Phase 3: `db.rs` (rusqlite bundled, schema PLAN §8, `PRAGMA user_version` migrations), make `fetch`
   (without `--dry-run`) store items with state `new`; URL normalisation (also strip `#fragment`); story grouping
   (`dedup.rs`). `Item.source/language` are already there for it.
2. Phase 6 follow-ups from ADR 005: drafts run short of `word_range` (adjust prompt or ranges);
   add `subject`/`team`/`scope` to the fact schema.

## Blockers / open questions
- Structured data source for the KB player import (Phase 5) — to decide, check terms of use.
