# Status

_Last updated: 2026-12-06_

## Current phase
**Phase 0 (benchmark) and Phase 1 (skeleton): DONE.** Next: Phase 2 (sources + fetcher).

## Done
- Plan v3 in `docs/PLAN.md` (v1 archived in `docs/archive/plan-v1-es.md`). ADRs 001–005.
- GPU + Ollama ready: kernel 7.0.0-44, NVIDIA 580.196.07, Ollama 0.40.21 detects the P1000 via cuda_v12
  (see `docs/notes/ollama.md`).
- Phase 0 benchmark (`docs/notes/benchmarks.md`, harness `scripts/bench/bench.py`): models chosen in ADR 005 —
  editor/verifier qwen3.5:4b, facts/writers gemma4 26B-A4B MoE (`gemma4-26b-a4b:q4km`, round 2); config updated. ADR 005 also amends PLAN §6 (structured
  subject/team/scope, deterministic dates, own-evidence numbers, sentence-level verifier, deterministic quote check).
- NBA source survey in `docs/notes/sources-nba.md` (CBS/NBA.com/HoopsHype blocked; Yahoo, Mundo Deportivo, ESPN, AS, Marca OK).
- Rust toolchain installed for the user (`~/.cargo`, rustup stable, edition 2024). PATH not modified.
- Crate `newsroom` at repo root. CLI with all subcommands; implemented: `config check`, `write --show-prompt`.
- `config.rs`: loads `global.toml` + every `config/areas/<id>/` (skips `_*`), strict TOML, cross-file validation.
- NBA area: 8 categories, 4 writers (recap, analyst, market, explainer), glossary, placeholder sources (inactive).
- `_template` area, shared skills, `system_prompts/faithfulness_rules.md`, `kb/relations.toml`.
- 8 tests green, clippy clean.
- Agent instructions work in Claude Code and opencode: `AGENTS.md` canonical, `CLAUDE.md` = `@AGENTS.md`, `.opencode/commands/` symlinks (ADR 004).

## Next step
1. Phase 2: pick 4–6 sources from `docs/notes/sources-nba.md` (test AS and Marca articles), write
   `config/areas/nba/sources.toml`, then `db.rs` + fetcher (RSS + JSON-LD `articleBody` first, then
   `body_selector`; strip embedded social posts).
2. Phase 6 follow-ups from ADR 005: drafts run short of `word_range` (adjust prompt or ranges);
   add `subject`/`team`/`scope` to the fact schema.

## Blockers / open questions
- Structured data source for the KB player import (Phase 5) — to decide, check terms of use.
