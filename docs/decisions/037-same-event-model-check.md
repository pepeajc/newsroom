# 037 — The local model checks for repeated events before a story is approved

- **Date:** 2027-01-01
- **Status:** accepted
- **Related:** ADR 007/013 (story grouping), ADR 018 (second look), ADR 029 (duplicate guard), ADR 036 (always pass)

## Context
Of the 89 news stories approved since 2026-12-18, 10 repeated an event already approved (Nike–Durant three times, the
Las Vegas franchise three times, the Lakers sale twice). The guard of ADR 029 wants the same category and a KB person
plus another entity: the two Lakers stories had different categories and share only the team; Las Vegas has no card.

## Decision
- `[general] same_event_check = true` (off by default; on for NBA). In `editor::choose`, a story the entity rule lets
  through is checked by `same_event::SameEvent` with the editor model, using title and RSS summary:
  1. **Find**: the new item and the numbered approved ones (last 48 h, published ≤ 36 h apart) → a number or 0.
  2. **Confirm**: that pair alone; the model names each item's event, then answers `same_event`.
- Only a confirmed pair is a duplicate: same `skip_reason` as ADR 029, and its slot goes to the next story.
- Any model error counts as "not a duplicate" (logged): repeating a story is better than losing one.
- Items of `always_pass` sources are never checked nor used for comparison: press pieces about a game stay possible
  next to its chronicle.

## Alternatives considered
- Text similarity (TF-IDF over title + summary) — real duplicates score 0.03–0.06, below unrelated stories (0.23).
- Embeddings (`semantic-dedup` branch) — below its threshold for the pair that motivated ADR 029.
- Relaxing the entity rule to one shared team — merges everything about a team.
- The find question alone — it found every duplicate, but pointed at unrelated stories in most of the others.

## Consequences
- 6–15 s per story about to be approved, against several minutes to write a duplicate.
- Battery `tests/eval/nba/same_event.toml` (48 stories, hand-labelled): `evaluate --area nba --same-event <file>`. Result:
  11/11 duplicates, 0 missed, 0 false, 1 open, 400 s with `qwen3.5:4b` (2027-01-01).
- Known doubt: a reaction to an event (VanVleet on the Bucks' penalty) can be taken for the event itself; the discard
  reason keeps it auditable.
- It compares representatives only and does not merge stories: articles of the discarded one add no media to the other.
