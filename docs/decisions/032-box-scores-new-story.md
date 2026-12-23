# 032 — Box scores always create their own story

- **Date:** 2026-12-23
- **Status:** accepted
- **Related:** ADR 031 (game chronicles), ADR 013 (entity story grouping), ADR 007 (persistence and dedup)

## Context
The morning run on 2026-12-23 fetched 3 box scores from ESPN (games from the previous night), but they did not make it to the digest. The box scores were grouped into existing preview stories:

- "Final: Washington Wizards 109, Toronto Raptors 102" → joined story 664 "Preview: Raptors at Wizards" (evaluated as `previews` on 2026-12-21)
- "Final: Denver Nuggets 126, LA Clippers 88" → joined story 663 "Preview: Nuggets at Clippers"
- Similar for the third game

Because the stories had already been evaluated as `previews`, the box score articles were marked `grouped` and never re-evaluated. The editor never saw them.

## Decision
Box scores (articles with `source` containing "Box Scores" or title starting with "Final:") always create a new story; they never join existing stories via title tokens or KB entities.

Implementation in `db::store_item`: detect `is_box_score` before the story matching logic; when true, skip the matching and insert a new story directly.

This is consistent with ADR 031: the box score is the definitive record of a game, the representative article of its story. A preview and the final score are different events, not different coverage of the same event.

## Consequences
- Every box score gets its own story, evaluated independently by the editor.
- Previews stay as previews; box scores become `games` stories with the box score as the representative article.
- The `extra_daily_quota.games = 8` cap still applies, so the morning run length is bounded.
- A regression test (`box_scores_do_not_join_preview_stories`) prevents this from happening again.

## Amendment: decided by the source kind (2026-12-23)
The first implementation matched the source name ("Box Score") and the title prefix ("Final:") inside `src/db.rs`,
which ties the code to one area's wording (AGENTS.md: no area specifics in `src/`). Now the caller decides:
`fetch` passes `own_story = true` to `Db::store_item_as` for items of a source with `kind = "results"` (one finished
game per item, ADR 031); `store_item` keeps the old behaviour for every other caller. Renaming the source or its
titles changes nothing. The regression test shows both sides: the same headline without the flag joins the preview.
