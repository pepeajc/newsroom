# 012 — Roster check (`kb check-rosters`)

- **Date:** 2026-12-08
- **Status:** accepted

## Context
Player and coach cards hold the current team (ADR 009 amendments, ADR 011); trades and coaching changes make
them stale. ADR 009 allows a compare-only check against NBA.com team pages. The code must not know the area
or the site (AGENTS.md), and the cards must never be edited automatically.

## Decision
- **`kb check-rosters --area <id>`** (`src/kb_rosters.rs`) fetches every team card's `roster_url` through the
  fetcher (`config/global.toml` UA, robots.txt, per-host rate limit), reads the people listed on the page,
  compares them with the cards on today's date and writes `kb/_proposals/<area>/rosters-<date>.md`.
  No page data is stored or copied into cards.
- **Where the names are comes from the area**: `[kb.roster_check]` in `area.toml` with `allowed_hosts`
  (a `roster_url` on another host is refused; adding one requires reading its terms, ADR 009),
  `json_selector` (element whose text is the page's JSON, e.g. Next.js `script#__NEXT_DATA__`) and
  `[[kb.roster_check.lists]]`: `relation` (a kind from `kb/relations.toml`, checked by `config check`),
  `pointer` (JSON Pointer to the array), `name_field`, optional `filter` (field → accepted values; NBA coaches:
  `Head Coach` or `Interim Head Coach`).
- **Matching**: listed name → `term_key` (accent/case fold) of card name, aliases and nicknames, only cards
  of the relation's subject kinds; ambiguous aliases are not used (pages list full names).
- **Report sections**: pages not checked (HTTP/robots/host/JSON errors, per page or per list); listed by a
  team the card does not have; listed with no card; listed with several cards sharing the name; current on
  the card but not listed by that team (only for pages and lists that were read).
- Run by hand for now; weekly inside `run` in Phase 8.

## Alternatives considered
- Hard-coding NBA.com's JSON layout in Rust: breaks the area-agnostic rule.
- Selector-based HTML scraping of the visible roster table: more fragile than the page's embedded JSON.
- Matching on the NBA.com player id: cards do not store site ids (only Wikidata); names + aliases suffice
  (first run: 525/525 players and 30/30 coaches matched).
- Applying changes automatically: forbidden by ADR 009/011; a human edits cards.

## Consequences
- First run (2026-12-08): 30/30 pages, no differences. Interim head coaches (SAC, WAS) needed the multi-value
  filter.
- If NBA.com changes its page layout, the affected lists appear under "Not checked"; only `area.toml` changes.
- A player whose card name and NBA.com name differ only by more than accents needs that name as an alias
  (the import already adds it, ADR 011).
