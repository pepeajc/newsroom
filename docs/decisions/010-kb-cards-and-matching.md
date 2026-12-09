# 010 — KB card format, entity matching and temporal graph

- **Date:** 2026-12-08
- **Status:** accepted

## Context
Step 6 of the pipeline (PLAN §5) must find, without an LLM, which KB entities a story mentions and how they
relate on the story's date. Errors here put wrong facts in K, so precision beats recall. Cards are edited by
hand and by `kb import`, so the format must be strict and checkable.

## Decision
- **One strict card struct** (`src/kb.rs`, `deny_unknown_fields`) for every kind (`team`, `player`, `coach`,
  `executive`); kind-specific fields are checked by `kb validate` (`conference`/`roster_url` team only,
  `position` player only, `nationality`/`birth_date` not on teams). Optional `wikidata` id = import key.
  File must be `<kind dir>/<id>.md`, id a lowercase ASCII slug. Every fact bullet needs `[source: …]`.
- **`kb/relations.toml` carries the rules**, not the code: `inverse` | `symmetric`, `derived`,
  `subject`/`object` kinds, `tense` (`current` forbids `until`, `past` requires it) and `exclusive` groups
  (`plays_for` + `played_for` share `team_membership`: no overlapping validity). Cards only use the keys;
  inverses exist only when reading the graph.
- **Dates**: `since`/`until` accept `YYYY`, `YYYY-MM`, `YYYY-MM-DD` (first day of the period); validity is
  half-open `[since, until)`, so a trade day is not an overlap.
- **Matching**: Aho-Corasick over name + aliases + nicknames + ambiguous aliases; accent-insensitive,
  whole-word, longest non-overlapping match wins. Case-insensitive, except **terms written without lowercase
  letters ("LA", "OKC") match case-sensitively**, so Spanish "la" never triggers "LA". A term in two cards
  must be an `ambiguous_alias` in all of them (validate error otherwise).
- **Ambiguous aliases need context**: each candidate is scored by the number of distinct unambiguous mentions
  related to it on the story's date; the best positive score wins (ties keep all). With no related
  candidate, one already named in the text is accepted; otherwise the term is reported as unresolved.
  Since ADR 013, leftover ambiguous terms may also confirm each other before being reported.
- **Graph**: relations valid on a date plus inverses; paths of 1–2 edges between mentioned entities
  (teammates and "his coach" are 2-hop paths through the team, so `teammate_of` is never stored).

## Alternatives considered
- Free-form `[attrs]` table per card: no typo protection; the four kinds cover sports areas.
- Accept ambiguous aliases whenever any candidate is mentioned: "LA" next to "Clippers" and three Lakers
  players resolved to both teams.
- Case-insensitive acronyms with a stopword list: language-specific and leaky ("la", "no", "es").

## Consequences
- `kb validate` / `kb search` are the debugging tools; `kb search --date` shows what step 6 will see.
- Non-ASCII uppercase letters that survive accent stripping (e.g. "Ø") only match with the card's case.
- Matched terms are shown accent-free (offsets refer to the folded text).
