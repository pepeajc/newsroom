# newsroom — local multi-agent newsroom (Rust + Ollama)

Daily pipeline: fetch NBA news (RSS/HTML) → dedup → editor agent scores/routes → facts agent builds a verified
fact sheet → specialised writers draft in Spanish → verifier checks every claim. Multi-area by config.
**Core rule: zero invention.** Drafts may only use the extracted text (S) and our KB cards (K).

## Read first
- `docs/STATUS.md` — current phase and the next concrete step. **Start here.**
- `docs/PLAN.md` — full design (source of truth). Jump to the § you need; don't read it all.
- `docs/decisions/` — ADRs (why). `docs/notes/` — gotchas, benchmarks, guides. `docs/README.md` indexes all docs.

## Conventions
- Everything in the repo is **English** (code, docs, config keys, prompts, KB, commits). Chat with the user is Spanish. Drafts are written in the area's `output_language` (es).
- The code must not know about specific areas (no "nba" in src/). Areas live in `config/areas/<id>/` + `kb/<id>/`.
- Config structs use `serde(deny_unknown_fields)`; add validation in `config.rs` for any new cross-file rule.
- Deterministic first, LLM second. Every LLM structured output uses a JSON Schema via Ollama `format`.
- Each phase ends with `scripts/check.sh` green, `docs/STATUS.md` updated, an ADR if a decision was made, and a commit.

## Commands
Rust lives in `~/.cargo/bin` (run `. "$HOME/.cargo/env"` if `cargo` is not on PATH).
```
scripts/check.sh                             # tests + clippy + config check + docs + script tests; also the pre-push hook
cargo test                                   # unit tests (use real config/ + temp copies)
cargo clippy --all-targets
cargo run -- config check                    # validate config/, print summary
cargo run -- fetch --area nba [--dry-run --bodies 2 [--full-body]]   # store new items in data/news.db / live listings + bodies
cargo run -- evaluate --area nba --limit 10  # prefilter + editor (needs Ollama); `--labelled tests/eval/nba/editor.toml` = quality check, no DB writes
cargo run -- evaluate --area nba --same-event tests/eval/nba/same_event.toml  # repeated-event battery (~7 min, no DB writes)
cargo run -- kb validate --area nba          # check KB cards; `kb search --area nba "<text>" [--date D]` = entities + relations
python3 scripts/kb/nba_players.py            # NBA.com rosters + Wikidata → data/kb-import/nba-players-<date>.json
cargo run -- kb import --area nba <file.json> [--dry-run]   # create new cards only; report in kb/_proposals/
cargo run -- kb check-rosters --area nba     # compare cards with NBA.com team pages; `kb proposals` lists reports
scripts/kb/backup.sh [dest] [keep]           # dated tarball of kb/ (local only; weekly timer ADR 023, keeps newest 8); reviewed reports go to _proposals/<area>/done/
scripts/kb/push.sh                           # mirror kb/ to the private GitHub repo (ADR 026; run by the weekly timer after backup.sh)
cargo run -- facts --area nba --limit 1      # body + fact sheet for approved stories (needs Ollama, ~5 min each)
cargo run -- write --area nba [--writer recap] [--limit 1]   # drafts for stories with a fact sheet
cargo run -- verify --area nba [--all] [--story ID] [--no-llm]   # A + B on pending drafts; --story limits to one story (--no-llm: deterministic only, nothing stored)
cargo run -- verify --area nba --labelled tests/eval/nba/verifier.toml [--model cloud:<id>]   # trap battery, no DB writes (ADR 020)
cargo run -- run [--area <id>] [--dry-run]   # whole pipeline per area + publish (ADR 019); needs Ollama
cargo run -- deliver --area nba [--dry-run] [--force] [--digest previas]   # one email per [[delivery.digests]] (ADR 028)
cargo run -- videos --area nba             # official YouTube channel uploads → story videos (ADR 033; needs YOUTUBE_API_KEY in env.local)
cargo run -- export --area nba [--day D]     # day's ready drafts as output/<area>/<day>/export.json for another app (ADR 028); image mandatory
cargo run -- serve [--port 8787]             # local dashboard: timer status, schedule, pipeline, controls (ADR 021)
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
| same_event.rs | daily selection: does a story repeat an approved event? find + confirm with the editor model (ADR 037), `--same-event` battery | post-8 |
| scores.rs | final scores in a sentence: winner's points first, agreement with the stored box score (ADR 038); used by `facts` and `verify` | post-8 |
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
| deliver.rs | `deliver`: ready drafts → sectioned HTML/text digest, Resend or file transport, idempotent per day (ADR 028) | post-8 |
| youtube.rs | `videos`: official channel uploads (Data API), embeddable check, KB-entity match to stories, budgeted search (ADR 033) | post-8 |
| pipeline.rs | `run` helpers: stage results, weekly roster due, summary (ADR 019) | 8 |

## Repo layout
`config/` (global.toml, skills/, areas/<id>/{area,sources,glossary}.toml + writers/) · `kb/` (cards, relations.toml) ·
`system_prompts/` (faithfulness_rules.md, …) · `tests/fixtures/` · `scripts/` (checks, bench, kb helpers) ·
`data/`, `output/` and the area KB data (`kb/<area>/`, `kb/_proposals/<area>/`) are git-ignored (local only).

## Agent tooling (Claude Code + opencode)
This file is the single source of agent instructions (`CLAUDE.md` only imports it; opencode reads it directly).
Custom commands live in `.claude/commands/` and `.opencode/commands/` symlinks them: never fork content between
tools, edit the canonical file. Keep instructions tool-agnostic.

## End of session
Run `/wrap-up` (both tools) to update STATUS.md and PLAN §10, add ADRs/notes and propose a commit.
