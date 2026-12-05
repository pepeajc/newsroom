# Status

_Last updated: 2026-12-05_

## Current phase
**Phase 1 — Skeleton and dev knowledge: DONE.** Phase 0 (environment/benchmark) partially done.

## Done
- Plan v3 in `docs/PLAN.md` (v1 archived in `docs/archive/plan-v1-es.md`). ADRs 001–004.
- Rust toolchain installed for the user (`~/.cargo`, rustup stable, edition 2024). PATH not modified.
- Crate `newsroom` at repo root. CLI with all subcommands; implemented: `config check`, `write --show-prompt`.
- `config.rs`: loads `global.toml` + every `config/areas/<id>/` (skips `_*`), strict TOML, cross-file validation.
- NBA area: 8 categories, 4 writers (recap, analyst, market, explainer), glossary, placeholder sources (inactive).
- `_template` area, shared skills, `system_prompts/faithfulness_rules.md`, `kb/relations.toml`.
- 8 tests green, clippy clean.
- Agent instructions work in Claude Code and opencode: `AGENTS.md` canonical, `CLAUDE.md` = `@AGENTS.md`, `.opencode/commands/` symlinks (ADR 004).

## Next step
1. **User (needs sudo):** reboot to fix NVIDIA driver/NVML mismatch → check `nvidia-smi`; install Ollama
   (`curl -fsSL https://ollama.com/install.sh | sh`).
2. Phase 0 benchmark: pull 2–3 candidates per role, run 3 real NBA articles (≥1 English), record
   tokens/s, RAM/VRAM, JSON validity, translation and number fidelity in `docs/notes/benchmarks.md`;
   write the models ADR and update `config/global.toml` + writer `model` fields (currently qwen3 placeholders).
3. Phase 2: choose 4–6 real NBA sources (EN + ES), check robots.txt/paywalls, document in `docs/notes/sources-nba.md`.

## Blockers / open questions
- Ollama not installed yet (needs sudo).
- Structured data source for the KB player import (Phase 5) — to decide, check terms of use.
