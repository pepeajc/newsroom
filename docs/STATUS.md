# Status

_Last updated: 2026-12-11_

## Current phase
**Phases 0–5: DONE** (Phase 5 = NBA knowledge base, steps 1–9 of `docs/notes/phase5-plan.md`; ADRs 009–013,
`src/kb.rs`, `src/kb_import.rs`, `src/kb_rosters.rs`; 30 team + 30 coach + 525 player cards in `kb/nba/`).
Phase 6 (facts and writers): steps 1–4 done (`docs/notes/phase6-plan.md`, ADRs 014–016); first live run done (4 drafts in `output/nba/2026-12-10/`, unverified). Phase 6 closed. **Phase 7 (verifier): DONE** (`docs/notes/phase7-plan.md`, ADRs 017–018). **Phase 8 (automation): steps done** — `run`, `output.rs`, systemd timer, `kb proposals` (ADR 019); optional items and verifier headline strictness still open.

## Done
- Plan v3 in `docs/PLAN.md` (v1 archived in `docs/archive/plan-v1-es.md`). ADRs 001–016.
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
- Phase 5 so far: terms read → ADR 009 (Wikidata CC0 import; roster check against NBA.com only, ESPN dropped
  because the Disney terms forbid automated access). ADR 010 + `src/kb.rs`: strict cards, rules in
  `kb/relations.toml` (subject/object kinds, tense, exclusive groups), partial dates with `[since, until)`,
  Aho-Corasick alias index (all-caps terms case-sensitive, ambiguous aliases resolved by related mentions on the
  date), 1–2 hop temporal paths. CLI `kb validate [--area]`, `kb search "<text>" [--area] [--date]`.
  Fixtures in `tests/fixtures/kb/demo/` (real team names, fictional people).
- Phase 5 step 5: 30 team cards (Wikidata ids, es/en aliases, ambiguous cities/codes/common-word nicknames,
  NBA.com `roster_url`) and 30 head-coach cards (names from NBA.com per ADR 009 amendment, rest from Wikidata;
  9 without `since`). `kb validate --area nba` clean.
- Phase 5 step 6 (ADR 011, ADR 009 amendment 2): `scripts/kb/nba_players.py` (NBA.com rosters for the current
  team + Wikidata identity joined on the NBA.com player id) → JSON; `kb import --area <id> <file> [--dry-run]`
  creates cards, never edits existing ones, makes shared aliases ambiguous, reports to
  `kb/_proposals/<area>/import-<date>.md`. 525 player cards imported, `kb validate` clean, re-import is a no-op.
- Phase 5 step 7 (ADR 012): `kb check-rosters --area <id>` (`src/kb_rosters.rs`) reads each team card's
  `roster_url` through the fetcher, extracts names as configured in `[kb.roster_check]` (`area.toml`: allowed
  hosts, JSON selector, lists with JSON Pointer / name field / value filter / relation), matches them against
  card names and aliases and writes `kb/_proposals/<area>/rosters-<date>.md` (team mismatch, no card, several
  cards, current on card but not listed, pages not checked). Compare-only. First run: 30/30 pages, no differences.
- Phase 5 step 8 (ADR 013): leftover ambiguous terms confirm each other in `AliasIndex::scan` ("Los Spurs
  pierden sin Wembanyama" now tags both); `fetch` groups stories in two tiers — title tokens (ADR 007), then
  KB entities (`kb::Tagger`, `dedup::same_event`: ≥ 2 shared teams or ≥ 3 shared entities, ±24 h). Replay of
  236 real titles: 8 new merges, all right, 2 es↔en. The Ayesha Curry second-hand item stays apart (not safe).
- Phase 6 step 1 (ADR 014): `src/facts.rs` + `system_prompts/facts.md`, `facts --area <id> [--limit N]`: body of approved
  articles → `articles.body`, KB entity ids, facts model (JSON Schema), checks in code (literal evidence, numbers,
  attribution, literal quotes, plausible `event_date`) → `fact_sheets`, state `has_facts`. First live run (1 story,
  ES business piece): 275 s, 8 facts + 1 quote kept, 2 dropped (paraphrased evidence; unattributed claim).
- Phase 6 step 2 (ADR 015): `src/kfacts.rs` adds `origin: "K"` facts (relation paths, own relations, dated card bullets valid on the event date) to each new sheet within `[kb]` budgets; no LLM.
- Phase 6 step 3 (ADR 016): `write --area <id> [--writer] [--limit]` (`src/writer.rs`): routed writers per story, compact sheet view, drafts in `output/<area>/<date>/` with front matter, `drafts` row `pending`, state `written`.
- Cloud backend (ADR 020, post-8): `src/cloud.rs` (OpenAI-compatible `/chat/completions`, inline
  `json_schema`, `reasoning_effort`, `usage.neurons`, 429/5xx retries), `src/llm.rs` (dispatch by
  `ModelSpec`), `src/envfile.rs` (`env.local` loader, env wins). `[models]` accepts a bare string (local)
  or `{ cloud = "<id>" }`; `[cloud]` in `global.toml`; `--model cloud:<id>` overrides one command on
  `facts` and `verify`. Comparison in `docs/notes/cloud.md`: the trap battery saturates (both local
  `qwen3.5:4b` and `@cf/openai/gpt-oss-120b` catch 8/8, the cloud in 32 s instead of ~25 min), but on the
  four real benchmark drafts the cloud verifier caught **0/6** known errors against 3/6 for the local model
  — bigger models are more permissive, so the verifier stays local and recall is a prompt problem. Defaults
  unchanged; `[cloud]` is opt-in capability.
- 132 tests green (synthetic fixtures in `tests/fixtures/`, wiremock), clippy clean.
- Agent instructions work in Claude Code and opencode: `AGENTS.md` canonical, `CLAUDE.md` = `@AGENTS.md`, `.opencode/commands/` symlinks (ADR 004).

## Next step
1. Phase 6 step 4 (skills) closed: stats table only with ≥3 comparable numbers, no invented reactions/importance, headline limited to the sheet, personas bound to the sheet; elided evidence accepted when every fragment is literal (ADR 014 amendment); nicknames added to 14 key player cards in `kb/nba/` (local only; e.g. Wemby, Giannis, SGA, KAT, Steph Curry, LeBron, KD).
2. Phase 6 follow-ups from ADR 005 are done: `subject`/`team`/`scope` are in the fact schema and prompt; word ranges were lowered (commit 4e3c0a1) and the 4 live drafts fall inside them (198–364 words). Re-check lengths on the next live run.
3. Phase 7 done: `verify --area nba` = Verification A (deterministic, ADR 017) + B (sentence verdicts with qwen3.5:4b, ADR 018), writer retry with the concrete problems (`writer_retries`), `verified`/`needs_review` + attempts + report in `drafts`, front matter updated, `<draft>.report.md` attached. Trap battery `verify --labelled tests/eval/nba/verifier.toml`: 8/8 traps, 0/2 false alarms. First live run: 3 drafts `verified` (all after 1 retry), 1 `needs_review` (market: the verifier keeps flagging headline/lead sentences that interpret the sheet).
4. First live `run --area nba` (2026-12-12): all stages ok, 5 drafts verified (8 ready, 1 needs_review in total). It showed two stories about the same final never grouped (ambiguous `Spurs`): fixed with a team-nickname rule (ADR 013 amendment; takes effect on newly fetched items, existing stories are not merged). Dashboard: `newsroom serve` (ADR 021). Phase 8 done except optionals: `run [--dry-run]` (fetch → evaluate → facts → write → verify → publish + weekly roster check), `output.rs` (`ready/` + `INDEX.md`, only `verified`), `deploy/systemd/` timer (`docs/notes/scheduling.md`), `kb proposals`. Not yet run live end to end. Open: verifier strictness on headlines/leads (consider a writer rule "headline = factual_headline wording") and the ensemble idea from ADR 005.

## Blockers / open questions
- Area KB data (`kb/nba/`, `kb/_proposals/nba/`) is local only (git-ignored, ADR 011); back it up / move it to a
  private repo when ready. A fresh clone has no NBA cards.
- More sources (Fox Sports etc.): deferred by the user on 2026-12-07; current 5 sources are enough to start.
  Revisit after real use (see `docs/notes/sources-nba.md`).
- Cloud: `facts` is the next candidate (to drop the ADR 005 caps that exist because the local model
  truncates), not the verifier (measured worse: 0/6 vs 3/6, see `docs/notes/cloud.md`). The editor stays
  local (already 3/3 on format); writers unmeasured. Also open: per-source opt-out before sending a body to
  a third party.
