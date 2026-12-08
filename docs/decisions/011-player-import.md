# 011 — Player import: NBA.com rosters + Wikidata identity, `kb import` contract

- **Date:** 2026-12-08
- **Status:** accepted

## Context
Phase 5 step 6 needs hundreds of player cards. Wikidata's team membership (P54) cannot give the current team:
stints often lack end dates (it lists 75 "current" Lakers). Identity data on Wikidata (names, birth dates,
nationality, position) is good and CC0. NBA.com team pages already back the coach cards (ADR 009 amendment).

## Decision
- **Sources** (user decision, see ADR 009 amendment 2): the current team (`plays_for`, no `since`) comes from
  the NBA.com roster on each team card's `roster_url`; identity comes from Wikidata, joined on the NBA.com
  player id (P3647). Scope: every current roster (525 players on 2026-12-08). Script:
  `scripts/kb/nba_players.py` (stdlib, robots.txt checked, 2 s between requests, SPARQL in batches of 150).
- **Area-specific scripts, generic importer.** The script writes JSON records; `kb import --area <id> <file>
  [--dry-run]` (`src/kb_import.rs`) knows nothing about the area. A record has the card fields (`id`, `kind`,
  `name`, `aliases`, `nicknames`, `ambiguous_aliases`, `wikidata`, `position`, `nationality`, `birth_date`,
  `relations`) plus `facts` (bullets, each with `[source: …]`) and `review` (notes for a human, not written).
  Strict: unknown fields are an error.
- **Import rules**: never edit an existing card (same id or same Wikidata item); only list its differences.
  Skip malformed records, duplicate ids, records whose relation target does not exist, and records whose name
  is already a term of another card (names are never ambiguous). A term equal to another card's name is
  dropped; a plain alias shared with any other card becomes ambiguous; existing cards that hold a shared term
  as a plain alias are listed to be fixed by hand. Every card is rendered and parsed before any file is
  written; then `kb validate` runs. Report: `kb/_proposals/<area>/import-<date>.md`.
- **Player terms** (script): name = Wikidata English label (NBA.com name added as an alias when different).
  The surname is always an `ambiguous_alias`: it counts only with context (team, coach, teammate or the full
  name in the same text, ADR 010). Wikidata aliases are kept only if they contain every word of the surname,
  have at most 5 words and no digits, quotes or parentheses; the rest (nicknames such as "Greek Freak",
  acronyms such as "SGA", junk) go to `review`. Single nationality → `nationality`; several → a "Citizenship"
  fact. Birth date: the single value, or the most precise one when the others are its prefixes; real conflicts
  are omitted and listed in `review`.

## Alternatives considered
- Wikidata P54 for the current team: stale/open-ended stints (above).
- A CSV contract (PLAN v3): lists (aliases, relations, facts) need ad-hoc encoding; JSON maps 1:1 to the card.
- Plain (unambiguous) surnames when unique in the KB: better recall on headlines ("Wembanyama domina…"), but
  common words ("Fox", "Holiday", "Rubio") would link wrong cards; precision first (ADR 010). Revisit with the
  open idea of letting two ambiguous terms confirm each other.

## Consequences
- 525 player cards in `kb/nba/players/` (`kb validate` clean). Nicknames are added by hand from the report.
- Re-running the script + import is safe: existing cards are only diffed. Trades are not applied
  automatically; `kb check-rosters` (step 7) will list them for a human.
- Cards now hold NBA.com-derived team membership; NBA.com's terms forbid republishing its content. Decision
  (user, 2026-12-08): area KB data (`kb/<area>/`, `kb/_proposals/<area>/`) is git-ignored and kept local;
  it may later live in a separate private repo. The code repo only versions `kb/relations.toml`, `kb/common/`.
