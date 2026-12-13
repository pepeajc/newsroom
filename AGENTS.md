# newsroom — local multi-agent newsroom (Rust + Ollama)

Daily pipeline: fetch NBA news (RSS/HTML) → dedup → editor agent scores/routes → facts agent builds a
verified fact sheet → specialised writers draft in Spanish → verifier checks every claim. Multi-area by config.
**Core rule: zero invention.** Drafts may only use the extracted text (S) and our KB cards (K).

## Read first
- `docs/STATUS.md` — current phase and the next concrete step. **Start here.**
- `docs/PLAN.md` — full design (source of truth). Jump to the § you need; don't read it all.
- `docs/decisions/` — ADRs (why things are the way they are). `docs/notes/` — gotchas, benchmarks, guides.

## Conventions
- Everything in the repo is **English** (code, docs, config keys, prompts, KB, commits). Chat with the user is Spanish. Drafts are written in the area's `output_language` (es).
- The code must not know about specific areas (no "nba" in src/). Areas live in `config/areas/<id>/` + `kb/<id>/`.
- Config structs use `serde(deny_unknown_fields)`; add validation in `config.rs` for any new cross-file rule.
- Deterministic first, LLM second. Every LLM structured output uses a JSON Schema via Ollama `format`.
- Each phase ends with: `cargo test` + `cargo clippy --all-targets` clean, `docs/STATUS.md` updated, ADR if a decision was made, commit.

## Commands
Rust lives in `~/.cargo/bin` (run `. "$HOME/.cargo/env"` if `cargo` is not on PATH).
```
cargo test                                   # unit tests (use real config/ + temp copies)
cargo clippy --all-targets
cargo run -- config check                    # validate config/, print summary
cargo run -- write --area nba --writer recap --show-prompt   # inspect an assembled prompt
cargo run -- fetch --area nba --dry-run --bodies 2 [--full-body]   # live listings + extracted bodies
cargo run -- fetch --area nba                # store new items in data/news.db, group stories
cargo run -- evaluate --area nba --limit 10  # prefilter + editor (needs Ollama), approve up to the daily cap
cargo run -- evaluate --area nba --labelled tests/eval/nba/editor.toml   # editor quality check, no DB writes
cargo run -- kb validate --area nba          # check KB cards
cargo run -- kb search --area nba "<text>" [--date YYYY-MM-DD]   # entities + relations step 6 would see
python3 scripts/kb/nba_players.py            # NBA.com rosters + Wikidata → data/kb-import/nba-players-<date>.json
cargo run -- kb import --area nba <file.json> [--dry-run]   # create new cards only; report in kb/_proposals/
cargo run -- kb check-rosters --area nba     # compare cards with NBA.com team pages; report in kb/_proposals/
cargo run -- facts --area nba --limit 1      # body + fact sheet for approved stories (needs Ollama, ~5 min each)
cargo run -- write --area nba [--writer recap] [--limit 1]   # drafts for stories with a fact sheet (needs Ollama)
cargo run -- verify --area nba [--all]       # A + B on pending drafts, retry writer, store verified/needs_review (needs Ollama)
cargo run -- verify --area nba --no-llm      # deterministic checks only, nothing stored
cargo run -- verify --area nba --labelled tests/eval/nba/verifier.toml   # trap battery, no DB writes
cargo run -- verify --area nba --labelled tests/eval/nba/verifier.toml --model cloud:@cf/openai/gpt-oss-120b   # same battery on the cloud backend (ADR 020)
cargo run -- run [--area <id>] [--dry-run]   # whole pipeline per area + publish (ADR 019); needs Ollama
cargo run -- serve [--port 8787]             # local dashboard: timer status, schedule, pipeline, controls (ADR 021)
cargo run -- kb proposals [--area nba]       # list reports in kb/_proposals/
```

## Module map (src/)
| File | Role | Phase |
|---|---|---|
| main.rs | clap CLI, dispatch | 1 |
| config.rs | load + validate `config/global.toml` and `config/areas/*` | 1 |
| writer.rs | prompt assembly (persona + skills + glossary + faithfulness rules + fact sheet) | 1 / 6 |
| fetcher/ | http.rs (UA, per-host rate limit, robots.txt), listing.rs (RSS/Atom, HTML links), extract.rs (body: JSON-LD → selector → auto, strips embeds) | 2 |
| db.rs | SQLite `data/news.db`, migrations (`user_version`), store items + assign stories (tokens, then KB entities) | 3 / 5 |
| dedup.rs | URL normalisation, title tokens, story similarity (ADR 007), entity tier `same_event` (ADR 013) | 3 / 5 |
| prefilter.rs | deterministic prefilter: age, include/exclude words (ADR 008) | 4 |
| ollama.rs | `/api/chat` client: JSON Schema `format`, explicit `num_ctx`, `think:false`, retries, timings | 4 |
| cloud.rs | OpenAI-compatible `/chat/completions` client (Cloudflare Workers AI): inline `json_schema`, `reasoning_effort`, `usage.neurons`, 429/5xx retries (ADR 020) | post-8 |
| llm.rs | dispatch by `ModelSpec`: local Ollama or cloud, one contract for every caller (ADR 020) | post-8 |
| envfile.rs | loads `env.local` (git-ignored) for credentials; process environment wins (ADR 020) | post-8 |
| editor.rs | editor agent: one item per story, batched scoring/routing, validation, daily selection (ADR 008) | 4 |
| kb.rs | KB cards (strict front matter), `kb/relations.toml` rules, `validate`, alias index (Aho-Corasick), temporal graph + 1–2 hop paths (ADR 010), `Tagger` for story grouping (ADR 013) | 5 |
| kb_import.rs | `kb import`: JSON records → new cards (never edits existing), shared aliases → ambiguous, report (ADR 011) | 5 |
| kb_rosters.rs | `kb check-rosters`: team `roster_url` pages → names via area `[kb.roster_check]` → mismatch report, compare-only (ADR 012) | 5 |
| facts.rs | `facts`: body download, entity ids, facts model → fact sheet checked in code (literal evidence, numbers, quotes), stored in `fact_sheets` (ADR 014) | 6 |
| kfacts.rs | K facts from KB cards/relations on the event date, `[kb]` budgets (ADR 015) | 6 |
| writer.rs (run) | `write`: routed writers, drafts in `output/` (ADR 016) | 6 |
| verifier.rs | `verify`: Verification A (numbers, quotes, proper nouns, rumour attribution; ADR 017), report, correction loop, `--labelled` trap battery | 7 |
| verifier_b.rs | Verification B: sentence split, verifier-model verdicts, flag rules (ADR 018); prompt `system_prompts/verifier.md` | 7 |
| output.rs | `publish`: `verified` drafts → `output/<area>/<date>/ready/` + `INDEX.md` (ADR 019) | 8 |
| serve.rs + web/index.html | `serve`: loopback dashboard (status, schedule, pipeline, install/enable/run actions; ADR 021) | 8 |
| sysd.rs | `systemctl --user` wrapper: parse state, fixed actions, render unit files (ADR 021) | 8 |
| pipeline.rs | `run` helpers: stage results, weekly roster due, summary (ADR 019) | 8 |

## Repo layout
`config/` (global.toml, skills/, areas/<id>/{area,sources,glossary}.toml + writers/) ·
`kb/` (cards, relations.toml) · `system_prompts/` (faithfulness_rules.md, …) · `tests/fixtures/` ·
`data/`, `output/` and the area KB data (`kb/<area>/`, `kb/_proposals/<area>/`) are git-ignored (local only).

## Agent tooling (Claude Code + opencode)
This file is the single source of agent instructions. `CLAUDE.md` only imports it (`@AGENTS.md`); opencode reads it directly.
Custom commands live in `.claude/commands/`; `.opencode/commands/` holds symlinks to them. Never fork content between tools:
edit the canonical file, add a symlink for new commands. Keep instructions tool-agnostic (no tool-specific syntax).

## End of session
Run `/wrap-up` (both tools) to update STATUS.md, add ADRs/notes and propose a commit.
