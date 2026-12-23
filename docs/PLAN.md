# Project Plan: Local Multi-Agent Newsroom (Rust + Ollama)

> Version 3 (2026-12-05). Supersedes v1 (Spanish), archived in `docs/archive/plan-v1-es.md`.
> This document is the **source of truth** for the design. Design changes are recorded as ADRs in `docs/decisions/`.
>
> **Language convention:** everything in the repo (docs, code, identifiers, config keys, internal prompts, KB cards, commits) is in **English**. The generated drafts are product output and are written in **Spanish** (`output_language = "es"`).

A Rust system that runs daily on a local machine. It pulls news (RSS or HTML), removes duplicates, scores relevance and produces **drafts** with specialised writer agents. It is organised by **topic areas**: the first one is the **NBA**; more will be added (each with its own sources, writers and knowledge base) without code changes.

Its guiding principle is **faithfulness**: drafts contain only information present in the extracted text or in our own **knowledge base** (`.md` cards for players, teams, coaches…), and every draft is automatically verified before it is accepted.

---

## 0. Design principles

1. **Zero invention (strict grounding).** The only allowed information sources are:
   - (S) the extracted text of the news item (or items, if several cover the same story);
   - (K) the cards of our knowledge base in `kb/`.
   The model's prior knowledge is **not** a valid source: it is used only for writing (language, style, translation), never to contribute facts.
2. **Machine-verifiable.** Every claim in a draft must be traceable to a literal span of S or K. Anything untraceable is flagged or removed.
3. **Drafts, not publications.** Output always requires human review and ships with a verification report and a link to the original source.
4. **Cheap first, LLM second.** Anything solvable with deterministic rules (filters, dedup, entity detection, number/quote checks) is done without an LLM.
5. **Multi-area by configuration.** A new area = one folder in `config/areas/` + one folder in `kb/`. The code knows nothing about "the NBA".
6. **Configurable without recompiling.** Sources, criteria, writers, skills, models and cards are editable files.
7. **Resumable.** Every item has a state in the DB; an interrupted run continues where it stopped.

---

## 1. Architecture and data flow

Runs for every active area (`run` = all, `run --area nba` = one).

```text
[config/areas/<area>/sources.toml]
        │
 (1) Fetcher RSS/HTML ── title + summary + date + language only
        │
 (2) Normalisation + dedup (SQLite) ── groups the same story across sources
        │
 (3) Deterministic prefilter ── keywords, age, max per source
        │
 (4) Editor agent (small model, batched JSON) ── relevance, category, writers
        │  approved only ▼
 (5) Full-text download (CSS selector or automatic extraction)
        │
 (6) Entity linking ── alias index over kb/<area>/ + kb/common/
        │                → cards + relations between mentioned entities
        │
 (7) Facts agent ── FACT SHEET: JSON list, each fact with a literal quote from S or K
        │              (quotes checked by substring match, no LLM)
        │
 (8) Area writers (profile + skills + glossary) ── write ONLY from the fact sheet
        │
 (9) Verifier ── a) deterministic: numbers, dates, scores, quotes, proper nouns
        │           b) LLM: each claim ↔ supporting fact
        │           → 1 retry with the list of issues; if still failing: "needs_review"
        ▼
[output/<area>/YYYY-MM-DD/<slug>--<writer>.md]  +  .report.md
        │
 (10) KB update proposals → kb/_proposals/<area>/ (human review, never auto-applied)
```

### Why a fact sheet
- Separates **what is said** (verified facts) from **how it is said** (writer style).
- Writers never see the raw text: only a closed list of facts with evidence.
- The full text (the most expensive thing to process on CPU) is read **once** per story, not once per writer.
- The verifier checks against a short, structured list.
- It handles **translation**: evidence stays in the source language (many NBA sources are in English) while the fact is phrased in Spanish.

---

## 2. Environment (development and runtime laptop)

| Resource | Value | Implication |
|---|---|---|
| CPU | i7-8750H, 6c/12t, AVX2 | Mostly CPU inference |
| RAM | 31 GB (~24 free) | A ~14B and a ~4B model fit together |
| GPU | Quadro P1000, 4 GB VRAM | Small model (3–4B) fully on GPU; large model partially offloaded |
| OS | Ubuntu 24.04 | systemd timer for the daily run |

**Models:** chosen in Phase 0 with a real benchmark (tokens/s, Spanish quality, **English→Spanish translation**, accuracy with numbers).

| Role | Approx. size | Requirements |
|---|---|---|
| Editor (triage) | 3–4B, on GPU | Reliable JSON, fast |
| Facts | 7–14B | Precise extraction, literal quotes, faithful translation |
| Writers | 12–14B | Spanish narrative quality, instruction following |
| Verifier | 3–8B | Reliable JSON, support judgement |

Candidates: Qwen3 and Gemma 3 families (or other current ones). Results in `docs/notes/benchmarks.md`, decision in an ADR.

**Mandatory Ollama settings** (centralised in `src/ollama.rs`):
- Explicit `num_ctx` (e.g. 8192): by default Ollama **silently truncates** context.
- `format` with a JSON Schema for every structured output.
- Low `temperature` for facts/verification (0–0.1), moderate for writing (0.3–0.6).
- `keep_alive` and **model-grouped execution** (all evaluations for all areas, then all fact sheets, etc.).

**Estimate** (to validate in Phase 0): ~8–10 min per finished draft. 5 stories/day × ~1.5 versions ≈ 1 h unattended per area.

---

## 3. Project layout

```text
editoralMultiAgent/                 # repo root = crate root (crate/binary: `newsroom`)
├── Cargo.toml
├── AGENTS.md                       # agent instructions, shared by Claude Code and opencode (see §12)
├── CLAUDE.md                       # just `@AGENTS.md` (Claude Code import)
├── .claude/commands/               # canonical custom commands (/wrap-up)
├── .opencode/commands/             # symlinks to .claude/commands/
├── docs/
│   ├── PLAN.md                     # this document
│   ├── STATUS.md                   # current state / next step
│   ├── decisions/                  # ADRs
│   └── notes/                      # ollama.md, sources-nba.md, benchmarks.md, new-area.md
├── config/                         # CONTROL PANEL
│   ├── global.toml                 # models, Ollama, scraping, verification, budgets
│   ├── skills/                     # skills SHARED across areas
│   │   ├── rigorous_tone.md
│   │   ├── seo_blog_structure.md
│   │   ├── source_attribution.md
│   │   └── absolute_dates.md
│   └── areas/
│       ├── _template/              # copy to create a new area
│       └── nba/
│           ├── area.toml           # categories, routing, prefilter, editor criteria
│           ├── sources.toml
│           ├── glossary.toml       # EN→ES terminology and allowed vocabulary
│           └── writers/
│               ├── profiles.toml
│               ├── prompts/        # persona of each writer in the area
│               └── skills/         # area-specific skills (game recap…)
├── kb/                             # OUR KNOWLEDGE BASE (source K)
│   ├── relations.toml              # relation types and their inverses (global)
│   ├── common/                     # cross-area entities (brands, media, public figures)
│   ├── nba/
│   │   ├── teams/*.md
│   │   ├── players/*.md
│   │   ├── coaches/*.md
│   │   └── executives/*.md
│   └── _proposals/<area>/          # generated suggestions awaiting review
├── system_prompts/                 # internal prompts: editor, facts, verifier, faithfulness_rules
├── data/news.db                    # SQLite (not versioned)
├── output/                         # drafts (not versioned)
├── tests/fixtures/                 # sample RSS/HTML/articles + recorded Ollama responses
└── src/
    ├── main.rs                     # CLI (clap): run | serve | fetch | evaluate | facts | write | verify | kb | config  [--area]
    ├── config.rs                   # load + validate global and areas
    ├── models.rs
    ├── db.rs                       # SQLite (rusqlite) + migrations
    ├── ollama.rs
    ├── fetcher/                    # rss.rs, html.rs, full_text.rs
    ├── dedup.rs
    ├── prefilter.rs
    ├── editor.rs
    ├── kb.rs                       # cards, alias index, temporal relation graph
    ├── facts.rs
    ├── writer.rs                   # assembles persona + skills + glossary + fact sheet
    ├── verifier.rs
    └── output.rs
```

---

## 4. Configuration

### A. `config/global.toml`
```toml
[models]                             # fixed in Phase 0, ADR 005
editor = "qwen3.5:4b"
facts = "gemma4-26b-a4b:q4km"
verifier = "qwen3.5:4b"

[ollama]
url = "http://localhost:11434"
num_ctx = 8192
keep_alive = "10m"

[scraping]
user_agent = "LocalNewsroom/0.1 (internal use)"
delay_between_requests_ms = 1500     # per domain
respect_robots_txt = true

[kb]
max_cards_per_story = 8
max_k_chars = 6000

[verification]
writer_retries = 1
check_numbers = true                 # numbers, scores and dates ∈ S ∪ K
check_quotes = true                  # quoted text ∈ fact-sheet quotes
check_proper_nouns = true            # names ∈ S ∪ K (incl. aliases) ∪ glossary
max_unsupported_claims = 0
```

### B. `config/areas/nba/area.toml`
```toml
id = "nba"
name = "NBA"
active = true
output_language = "es"

[general]
relevance_threshold = 7
max_stories_per_day = 5
editor_batch_size = 10
max_age_hours = 36

[prefilter]
include_words = []                   # empty = no positive filter
exclude_words = ["betting", "odds", "fantasy", "sponsored", "apuestas"]

[classification]
categories = [
  "games",          # recaps and results
  "trades",         # trades and signings
  "injuries",
  "analysis",
  "records",
  "draft",
  "league_business",
  "discard",
]

[classification.descriptions]       # optional, one line per category, shown to the editor
records = "On-court statistical milestones and all-time records (career totals, firsts, streaks)."
# ...

# WHICH writers are allowed per category; the editor picks a subset, never outside the list.
[routing]
games           = ["recap", "explainer"]
trades          = ["market"]
injuries        = ["recap"]
analysis        = ["analyst"]
records         = ["analyst", "explainer"]
draft           = ["analyst"]
league_business = ["market"]

[selection]
priority_topics = [
  "Notable game results and exceptional individual performances",
  "Confirmed trades and signings",
  "Injuries to relevant players",
  "Records and historic milestones",
]
ignore_topics = ["Clickbait", "Betting content", "Advertorials"]
# Rumours are core NBA content. Accepted only if the source attributes them to a named
# reporter or outlet; the writer must keep that attribution.
rumours = "attributed_only"
editor_instructions = """
Prefer items with verifiable data (stats, results, official confirmations).
Routine game recaps with nothing remarkable score low.
"""
```

### C. `config/areas/nba/sources.toml`
```toml
[[sources]]
name = "English RSS source"
active = true
kind = "rss"
language = "en"
url = "https://example.com/nba/feed/"   # the feed URL, not the homepage
body_selector = "div.article-body p"    # optional; automatic extraction if missing
url_contains = "/nba/"                  # optional; keep only matching URLs (site-wide feeds)
max_items = 30

[[sources]]
name = "Spanish source without RSS"
active = true
kind = "html"
language = "es"
url = "https://example.es/baloncesto/nba"
link_selector = "article h2 a"
body_selector = "div.cuerpo p"
```
Real sources are selected in Phase 2; their quirks (selectors, paywalls, cadence) go in `docs/notes/sources-nba.md`.

### D. `config/areas/nba/glossary.toml`
Consistent terminology for translation. Also feeds the verifier's "allowed vocabulary" (capitalised terms that are not KB entities).
```toml
[terms]
"triple-double" = "triple-doble"
"rebound" = "rebote"
"assist" = "asistencia"
"trade deadline" = "fecha límite de traspasos"
"Most Valuable Player" = "MVP"

[allowed_vocabulary]
list = ["NBA", "MVP", "All-Star", "Western Conference", "Conferencia Oeste", "Eastern Conference", "Conferencia Este", "Playoffs", "Play-In"]
```

### E. `config/areas/nba/writers/profiles.toml`
```toml
[[writers]]
id = "recap"
name = "Game recap writer"
model = "<model-14b>"
temperature = 0.4
persona = "prompts/recap.md"
skills = ["skills/game_recap.md", "@common/absolute_dates.md", "@common/rigorous_tone.md"]
word_range = [350, 600]

[[writers]]
id = "analyst"
name = "Stats analyst"
model = "<model-14b>"
temperature = 0.3
persona = "prompts/analyst.md"
skills = ["skills/stats_table.md", "@common/rigorous_tone.md"]
word_range = [500, 900]

[[writers]]
id = "market"
name = "Trades and market specialist"
model = "<model-14b>"
temperature = 0.3
persona = "prompts/market.md"
skills = ["@common/source_attribution.md", "@common/rigorous_tone.md"]
word_range = [300, 600]

[[writers]]
id = "explainer"
name = "General-audience explainer"
model = "<model-14b>"
temperature = 0.6
persona = "prompts/explainer.md"
skills = ["@common/seo_blog_structure.md"]
word_range = [300, 500]
```
`@common/` = `config/skills/`. Skills only govern **form**; none may ask to contribute facts. The assembler always appends the fixed block `system_prompts/faithfulness_rules.md`, which cannot be disabled per profile. Prompts are written in English and instruct the model to write in the area's `output_language`.

### F. Creating a new area
1. Copy `config/areas/_template/` → `config/areas/<id>/` and fill `area.toml`, `sources.toml`, `glossary.toml` and writers.
2. Create `kb/<id>/` with its entity types.
3. `cargo run -- kb validate --area <id>` and `cargo run -- run --area <id> --dry-run`.
4. Record an ADR. Step-by-step guide in `docs/notes/new-area.md`.

---

## 5. Knowledge base (`kb/`)

Markdown cards with TOML front matter (`+++`), versioned in git. Content in English.

**Team** (`kb/nba/teams/los-angeles-lakers.md`):
```markdown
+++
id = "los-angeles-lakers"
kind = "team"
name = "Los Angeles Lakers"
aliases = ["Lakers", "LA Lakers"]          # matching ignores accents and case
ambiguous_aliases = ["Los Angeles", "LA"]   # shared with the Clippers: only with context
conference = "West"
updated = 2026-12-01
+++

## Facts
- <verified fact> [source: ...]
```

**Player** (fictional example, `kb/nba/players/example-player.md`):
```markdown
+++
id = "example-player"
kind = "player"
name = "Example Full Name"
aliases = ["E. Player", "Player"]
nicknames = ["The Example"]
ambiguous_aliases = ["Player"]
position = "PG"
nationality = "ES"
updated = 2026-12-01

[[relations]]
kind = "plays_for"
target = "los-angeles-lakers"
since = "2025-02-06"                # relations have validity (mid-season trades)

[[relations]]
kind = "played_for"
target = "other-team"
since = "2021-10"
until = "2025-02-06"
+++

## Stable facts
- (2021-06) Selected Xth overall in the Draft. [source: ...]
- (2024) Named an All-Star. [source: ...]
```

**Card content rules**
- **Stable** data (draft, career path, awards, records, nationality). Season stats expire quickly: either omit them or date them, and the writer must present them as dated.
- Every fact has a date and a source.
- `kb/relations.toml` defines kinds and inverses (`plays_for` ↔ `has_player`, `coaches` ↔ `coached_by`, `played_for`, `traded_to`, `agent_of`, `partner_of`…) and their rules: allowed subject/object kinds, `tense` (current/past), `exclusive` groups (no overlapping validity). `teammate_of` is derived (2-hop path through the team), never written. Details: ADR 010.
- Strict front matter: kind-specific fields (`conference`, `roster_url` teams; `position` players), optional `wikidata` id, `since`/`until` as `YYYY[-MM[-DD]]`, validity `[since, until)`.

### How it is used (step 6, no LLM)
1. **Alias index** (Aho-Corasick) over name, aliases and nicknames of the area's cards + `common/`.
2. Scan the text → mentioned entities. Whole-word, accent-insensitive; case-insensitive except all-caps terms ("LA"), which match case-sensitively. Ambiguous aliases count only with context: the candidate related to the most unambiguous mentions on the story's date wins (ADR 010).
3. **Relations with temporal validity**: only relations valid on the story's date count. For every pair of mentioned entities, find 1–2 hop paths (e.g. *A plays_for Lakers* + *B coaches Lakers* ⇒ "B is A's coach"; *A* and *C* `plays_for` the same team ⇒ teammates).
4. Card and character budget (in `global.toml`), prioritising the most mentioned entities.
5. If S contradicts K (typical: a recent trade), **S wins**; the contradiction goes to the report and to `_proposals/` so the card gets updated.

### Initial NBA load (Phase 5)
Hand-writing ~30 teams and ~450 players is not viable. Plan:
- **Teams (30)**: generated template + manual review.
- **Players**: `scripts/kb/nba_players.py` (NBA.com rosters + Wikidata identity) writes a JSON file; `kb import --area nba <file.json>` generates cards from it and never edits existing ones (ADRs 009, 011). Every current roster is imported (525 players on 2026-12-08).
- Nicknames and ambiguous aliases are reviewed by hand: they drive precision the most.

### Maintenance
- `kb validate`: unique ids, existing relation targets, aliases duplicated across cards, overlapping validity (a player on two teams at once).
- `kb search "<text>"`: shows detected entities and relations (debugging).
- `kb check-rosters --area <id>`: reads each team card's `roster_url` (where the names are: `[kb.roster_check]` in `area.toml`), compares with the cards and writes `_proposals/<area>/rosters-<date>.md` (trades, missing cards, people no longer listed). Compare-only (ADRs 009, 012); weekly inside `run` in Phase 8.
- `kb proposals`: lists the reports in `kb/_proposals/<area>/` (import and roster reports), newest first. Generating suggestions from fact sheets (new facts, frequent entities without a card) is not built. **Never** edits cards automatically.

---

## 6. Invention control

| Layer | Mechanism | Cost |
|---|---|---|
| Input | The writer never sees raw text, only the fact sheet (S+K) | — |
| Facts | Every fact carries literal `evidence` (source language); checked by normalised substring match against S or K. Missing ⇒ fact dropped. Every number in the fact text must be in its own evidence (ADR 005) | Deterministic |
| Prompt | Fixed faithfulness block + low temperature + "if a datum is not in the sheet, do not write it" | — |
| Verification A | Numbers, scores (`112-108`), dates, proper nouns and quoted text in the draft must exist in fact sheet/S/K/glossary | Deterministic |
| Verification B | Code splits the draft into numbered sentences; the LLM returns one verdict per sentence (`supported`/`unsupported`/`contradicted` + fact ids). Missing item = flagged (ADR 005). The sheet's `factual_headline` goes in the prompt as `TITLE` so the draft title can be checked against it (ADR 018 amendment) | 1 call |
| Correction | 1 retry with the concrete list of issues; still failing → `needs_review` | 1 call |
| Output | Front matter with sources, writer, model, verification status + attached report | — |

**NBA specifics**
- **Numbers**: normalise `28.5` ↔ `28,5`, `1,000` ↔ `1.000`, "28 pts" ↔ "28 puntos"; scores in either team order. A number in the draft absent from the sheet = error.
- **Translated quotes**: the sheet stores `original_text` and `translation`. A quote in the draft must match one of them; translation fidelity is judged by the LLM verifier. The report flags translated quotes.
- **Dates**: games are played in US time. "Last night" in the source ≠ "anoche" in Spain. Facts store absolute dates and the `absolute_dates.md` skill enforces them.
- **Rumours**: a fact of kind `rumour` requires `attribution`; the verifier checks the draft keeps it.
- **From the Phase 0 benchmark (ADR 005)**: facts carry structured `subject`/`team`/`scope`; dates are resolved
  in code, not written by the model; caps ≤20 facts, ≤6 quotes, evidence ≤200 chars, explicit `num_predict`;
  embedded social posts are stripped at extraction; altered quotes are only caught deterministically.

Fact sheet format (JSON Schema enforced in Ollama):
```json
{
  "factual_headline": "...",
  "event_date": "2026-12-04",
  "facts": [
    {"id": "f1", "kind": "datum", "text": "...", "subject": "...", "team": "...", "scope": "game|season|career", "origin": "S", "evidence": "literal span", "source_url": "..."},
    {"id": "f2", "kind": "rumour", "text": "...", "origin": "S", "evidence": "...", "attribution": "reporter or outlet"},
    {"id": "f7", "kind": "datum", "text": "...", "origin": "K", "entity": "example-player", "date": "2024"}
  ],
  "quotes": [{"id": "q1", "speaker": "...", "original_text": "...", "translation": "..."}]
}
```

---

## 7. Dependencies (added with `cargo add` at current versions)

`tokio`, `reqwest` (json, gzip), `feed-rs`, `scraper`, `texting_robots`, `futures`, `rusqlite` (bundled), `serde`, `serde_json`, `toml`, `jiff` (ADR 006: replaces `chrono`; no readability crate), `anyhow`, `clap` (derive), `tracing` + `tracing-subscriber`, `url`, `aho-corasick`, `strsim`, `unicode-normalization`, `sha2`, `csv`.
Tests: `insta` (snapshots) and `wiremock` (fake feeds and Ollama).

---

## 8. SQLite schema (`data/news.db`)

```sql
CREATE TABLE stories (                -- same news across several sources
  id INTEGER PRIMARY KEY,
  area TEXT NOT NULL,
  ref_title TEXT NOT NULL,
  created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE articles (
  id INTEGER PRIMARY KEY,
  area TEXT NOT NULL,
  url TEXT NOT NULL,
  normalized_url TEXT UNIQUE NOT NULL,
  source TEXT NOT NULL,
  language TEXT NOT NULL,
  title TEXT NOT NULL,
  summary TEXT,
  body TEXT,                          -- only once approved
  published_at DATETIME,
  story_id INTEGER REFERENCES stories(id),
  state TEXT NOT NULL DEFAULT 'new',
    -- new | prefiltered_out | grouped | evaluated | discarded | approved | has_body | has_facts | written | error
    -- grouped: another article of the same story was evaluated (ADR 008)
  skip_reason TEXT,                   -- why prefilter/editor dropped it (migration 2)
  error TEXT,
  created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX idx_articles_area_state ON articles(area, state);

CREATE TABLE evaluations (
  article_id INTEGER PRIMARY KEY REFERENCES articles(id),
  model TEXT NOT NULL, score INTEGER, category TEXT,
  writers TEXT,                       -- JSON
  reason TEXT, prompt_version TEXT,
  rumour TEXT,                        -- none | attributed | unattributed (migration 2)
  approved_at TEXT,                   -- set when the story won a daily slot (migration 2)
  created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE fact_sheets (
  story_id INTEGER PRIMARY KEY REFERENCES stories(id),
  model TEXT NOT NULL, json TEXT NOT NULL,
  entities TEXT,                      -- JSON list of kb ids
  dropped_facts INTEGER DEFAULT 0,
  created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE drafts (
  id INTEGER PRIMARY KEY,
  story_id INTEGER NOT NULL REFERENCES stories(id),
  writer_id TEXT NOT NULL, model TEXT NOT NULL,
  file_path TEXT NOT NULL,
  verification TEXT NOT NULL,         -- verified | needs_review
  attempts INTEGER DEFAULT 1,
  report TEXT,                        -- JSON
  duration_s REAL,
  created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
  UNIQUE(story_id, writer_id)
);
```
Numbered migrations in `src/db.rs` (`PRAGMA user_version`). Timestamps are stored as TEXT `YYYY-MM-DDTHH:MM:SSZ` (ADR 007).

---

## 9. Output

`output/nba/2026-12-05/lakers-beat-celtics--recap.md` (body in Spanish):
```markdown
+++
title = "..."
area = "nba"
category = "games"
writer = "recap"
model = "<model-14b>"
sources = ["https://...", "https://..."]
entities = ["los-angeles-lakers", "boston-celtics", "example-player"]
editor_score = 8
verification = "verified"            # or "needs_review"
generated = 2026-12-05T07:42:00+01:00
+++

(draft body, in Spanish)

---
Fuente: [Original outlet](https://...)
```
Plus a `.report.md`: facts used, facts dropped for lack of evidence, unsupported claims, translated quotes, S↔K contradictions and timings.

---

## 10. Roadmap

Each phase ends with: green tests, updated `docs/STATUS.md`, an ADR if decisions were made, and a commit.

### Phase 0 — Environment and model benchmark
- [x] Reboot to fix the NVIDIA driver (driver/NVML mismatch); check `nvidia-smi`.
- [x] Install rustup (stable).
- [x] Install Ollama (native, systemd service).
- [x] Benchmark 2–3 candidates per role with 3 real NBA articles (at least one in English): tokens/s, VRAM/RAM, JSON validity, translation, number fidelity.
- [x] `docs/notes/benchmarks.md` + models ADR; replace the `qwen3` placeholders in config.

### Phase 1 — Skeleton and dev knowledge
- [x] `git init`, `.gitignore` (`data/`, `output/`, `target/`), `AGENTS.md` (+ `CLAUDE.md` import), `docs/STATUS.md`, ADR template, `/wrap-up` command.
- [x] Crate at repo root, CLI with empty subcommands and `--area`, `tracing`, `config check`.
- [x] `config.rs`: load `global.toml` + discover areas + **validation** (routed writers exist, skills exist incl. `@common/`, consistent categories).
- [x] `config/areas/_template/` and the `nba` area with the initial writers.
- [x] Prompt assembler (persona + skills + glossary + faithfulness rules); `write --show-prompt`.

### Phase 2 — Fetcher
- [x] Select 4–6 NBA sources (English and Spanish), checking robots.txt and paywalls.
- [x] RSS (`feed-rs`) and HTML (`scraper`) in parallel with per-domain rate limit, robots.txt, User-Agent.
- [x] Full text: JSON-LD `articleBody` → CSS selector → automatic extraction → cleanup (ADR 006).
- [x] Fixtures in `tests/fixtures/`; `fetch --area nba --dry-run`.
- [x] `docs/notes/sources-nba.md`.

### Phase 3 — Persistence and dedup
- [x] SQLite + migrations + states (ADR 007).
- [x] URL normalisation (strip `utm_*`, trailing `/`, `www`, http/https, `#fragment`).
- [x] Story grouping by title similarity + a 48 h window (ADR 007). Cross-language via shared KB entities → Phase 5 (ADR 013).

### Phase 4 — Prefilter and Editor agent
- [x] Deterministic prefilter (ADR 008).
- [x] Ollama client (`num_ctx`, JSON Schema, retries, timings).
- [x] Batched evaluation on title + summary, one per story; validation against area config; rumour policy; daily cap.
- [x] `evaluate --area nba --limit N`.

### Phase 5 — NBA knowledge base
- [x] Card format, `relations.toml`, relations with validity (ADR 010).
- [x] Alias index (Aho-Corasick) with ambiguous aliases and nicknames.
- [x] Temporal graph and 1–2 hop paths.
- [x] `kb validate`, `kb search`, `kb import` (JSON, ADR 011).
- [x] Initial load: 30 teams + 525 players + 30 coaches (ADRs 009, 011).
- [x] `kb check-rosters`: compare-only validation of active rosters against NBA.com → `_proposals/` (ESPN dropped: Disney terms forbid automated access, ADR 009; design ADR 012).
- [x] Cross-language story merge by shared KB entities: second tier after title tokens (ADR 013).
Step-by-step plan: `docs/notes/phase5-plan.md`.

### Phase 6 — Facts and Writers — DONE (ADRs 014–016, `docs/notes/phase6-plan.md`)
- [x] Facts agent with JSON Schema, translation and evidence checks (ADR 014; `facts --area <id>`).
- [x] K-fact injection within budget.
- [x] NBA writers (recap, analyst, market, explainer) and skills (game recap, stats table, attribution, absolute dates).
- [x] `.md` output with front matter; model-grouped execution.

### Phase 7 — Verifier — DONE (ADRs 017–018, `docs/notes/phase7-plan.md`)
- [x] Deterministic checks (normalised numbers, scores, dates, original/translated quotes, proper nouns, rumour attribution).
- [x] LLM claim ↔ fact verification (sentence-level verdicts).
- [x] Correction loop and report.
- [x] Battery of "trap" drafts (altered stats, player on the wrong team, invented quote, unattributed rumour) the verifier must catch.

### Phase 8 — Automation and continuous improvement
- [x] Full, resumable `run` for all active areas; final summary (ADR 019).
- [x] systemd timer with `Persistent=true`. NBA timing: Spanish morning (games end overnight) (`deploy/systemd/`).
- [x] `kb proposals` → `kb/_proposals/` (lists reports).
- [ ] (Optional) Structured game data (box scores) as an extra S source, more reliable than prose for stats.
- [ ] (Optional) Semantic dedup with local embeddings.
- [x] Local dashboard `serve` (timer state, schedule, pipeline, controls; ADR 021) and optional cloud backend (ADR 020), added after the original Phase 8 list.
- [x] Digests per content type (crónicas / noticias / previas, ADR 028 amendment) and YouTube videos from official channels with an embed minimum for noticias (ADR 033), added 2026-12-23.

### Phase 9 — Second area
- [ ] Create a second area from `_template/` following `docs/notes/new-area.md`; refine the template and guide with what was learned.

### Suggested assistant model per phase (development session)
Advice for whoever drives the coding assistant, not a pipeline setting (the pipeline models are in `config/global.toml`, ADR 005).
Default to the mid-size model; move up only where the work is design-heavy, down never (the repo has many cross-file rules).

| Phase / step | Suggested model | Why |
|---|---|---|
| 6 step 4 — writer skills, KB nicknames | Mid-size (Sonnet) | Text/config edits judged on real drafts |
| 7 — verifier **design** (check list, per-sentence prompt, trap battery, ADR) | Top model (Opus/Fable) | Subtle: a weak design lets inventions through; a design review is cheap next to bad checks |
| 7 — verifier implementation, tests | Mid-size | Follows the ADR |
| 8 — `run`, systemd timer, `kb proposals` | Mid-size | Plumbing |
| 9 — second area | Mid-size; top model to review the template/guide changes | Mostly config and KB cards |
| Any phase — cross-cutting refactor or a bug that survives two attempts | Top model | Needs to hold the whole pipeline in mind |

---

## 11. Legal and editorial considerations
- Respect `robots.txt` and terms of use; limited request rate; never bypass paywalls.
- Always cite and link the original source; drafts are rewrites for review, not copies.
- Person cards: only verified, sourced data; no sensitive personal data without editorial justification.
- Check the terms of use of any structured data source that is imported.

---

## 12. Development knowledge (to cut tokens across sessions)

| File | Content | Updated when |
|---|---|---|
| `AGENTS.md` | ≤ 80 lines: purpose, commands, module map, conventions, links to docs. Read by opencode; `CLAUDE.md` imports it for Claude Code (ADR 004) | Structure or commands change |
| `docs/STATUS.md` | Current phase, done, concrete next step, blockers | End of every session (`/wrap-up`) |
| `docs/decisions/NNN-*.md` | Decision, alternatives, rationale (≤ 20 lines) | Every non-trivial decision |
| `docs/notes/*.md` | Known issues, Ollama tricks, per-source quirks, benchmarks, new-area guide | Something non-obvious is discovered |
| `docs/README.md` | Index of every document; `scripts/check_docs.py` enforces it and the ADR numbering (ADR 022) | Adding or renaming a document |
| `README.md` | Human on-ramp: requirements, pipeline commands, dashboard, scheduling | Launch flow or user-facing commands change |
| `docs/notes/history.md` | Done log of finished phases (STATUS keeps only the recent ones) | A phase closes |
| `scripts/check.sh` | tests + clippy + config + docs + script tests, also the `pre-push` hook (ADR 022) | Checks change |
| Agent-private memory | User preferences and personal context (not shared between tools — anything project-relevant goes in the repo) | As they come up |

Rule: if it took effort to discover and cannot be inferred from the code, write it down in `docs/notes/`.
`scripts/check.sh` must be green before a commit.
