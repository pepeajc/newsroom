# 036 — Scoreboard games pass whatever the editor scores

- **Date:** 2026-12-30
- **Status:** accepted

## Context
The editor prompt says a box score is worth 8, but the 4B model scored some of them 4 (open point of ADR 034). On
2026-12-29 it scored all 4 new box scores and all 15 new previews 4: 13 news items went out, no chronicle, no preview.
Lowering `category_threshold` again (ADR 030) would also let weak press items of those categories in.

## Decision
- `[general.always_pass]`, by source kind: `results = { category = "games", writers = ["recap"] }`,
  `schedule = { category = "previews", writers = ["preview"] }`. The source already says what the item is, so category,
  writers and "not a rumour" come from config, and the score is raised to the category's threshold if it is lower.
- The editor still scores these items: its score ranks the games inside the daily quota (8 and 5, unchanged). If it gives
  no answer the item passes at the threshold. Ties go to the first item listed, i.e. the earliest game.
- These items skip the duplicate guard (ADR 029): on 2026-12-30 it dropped Thunder–Bucks and 76ers–Kings as repeats of
  press stories about those teams' previous games. Press stories are still compared with them.
- An article of such a source represents its story. Validation: the category needs an `extra_daily_quota` and must
  route to those writers.

## Alternatives considered
- More prompt wording — the instruction was already explicit; a small model does not follow it reliably.
- No model call for these items — loses the ranking on nights with more games than slots.

## Consequences
- Previews and chronicles fill their quotas whenever there are games: longer runs (~12 min per chronicle, ADR 034).
- Items discarded before this change stay discarded.
