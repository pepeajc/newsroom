# 024 — Writer length ranges calibrated to lean fact sheets

- **Date:** 2026-12-15
- **Status:** accepted

## Context
The length gate (ADR 017 amendment) makes a draft outside its writer's `word_range` `needs_review`, while
faithfulness rule 6 tells the writer to produce a shorter text rather than pad when the fact sheet is thin.
Live drafts show the conflict is real and not isolated:

| Draft | Writer | S facts + quotes | Words | Old range |
|---|---|---|---|---|
| 301 Wagner | recap | 8 + 1 | 128 | 150–500 |
| 131 Curry (old) | recap | 6 + 1 | 136 | 150–500 |
| 231 Porter trade | market | 8 + 0 | 144 | 200–500 |

The writers covered all S facts in those drafts; reaching the old minimums would require padding or invention.

## Decision
- Lower the NBA minimums where real lean drafts fell short: `recap` 150 → **120**, `market` 200 → **140**.
  `analyst` (250–700) and `explainer` (200–450) stay: observed drafts with 8 S facts reached 263 and 278 words.
- Keep both the length gate and faithfulness rule 6 unchanged; the maximum is still enforced against padding.
- Add `verify --story <ID>` (used with `--all`) so a single `needs_review` draft can be re-checked without
  re-verifying every draft of the area.
- Regression test `nba_word_ranges_accept_lean_live_drafts` in `src/config.rs` ties the configured ranges to the
  observed short drafts.

## Alternatives considered
- Drop the lower bound from the gate — loses the editorial minimum for sheets that do support a longer piece.
- Adaptive minimum from the number of S facts — clever but opaque and brittle; a configured floor is easier to reason about.
- Ask the writer to expand more / raise the prompt — would push against rule 6 and risks padding.
- Leave 301 as `needs_review` for a human every time — repeats on every thin source.

## Consequences
- Faithful lean drafts now verify instead of piling up in `needs_review`; very short (< 120 recap / < 140 market)
  drafts still go to a human.
- If future writers/sources routinely produce even leaner sheets, re-measure and adjust the profile ranges (not the gate).
- Story 301 re-verifies as `verified` with `cargo run -- verify --area nba --all --story 301`.

## Amendment (2026-12-24): previews
- `preview` minimum 120 → **70**: scoreboard items give ~7 facts and faithful drafts have 83–101 words (ADR 034).
