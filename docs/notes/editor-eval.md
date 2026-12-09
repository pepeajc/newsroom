# Editor evaluation (labelled set)

`cargo run -- evaluate --area nba --labelled tests/eval/nba/editor.toml` runs the editor prompt on 35 real
items (fetched 2026-12-07) without touching the DB and prints, per item, score, category, rumour label,
outcome (PASS = would be eligible for approval) and flags: `C` category not in the labelled set, `P` outcome
differs from the label. Mismatches print the label, its note and the model's reason. ~5 min on the P1000.

Labels are editorial judgments: `categories` lists every acceptable category, `pass` is omitted when either
outcome is fine. Non-news formats (opinion, speculative lists, mock drafts) also accept `discard`.

## Results (qwen3.5:4b)
| Prompt | Category | Outcome | Notes |
|---|---|---|---|
| Phase 4 (comma list of categories) | 29/35 | 23/27 | Jordan donation → `records` (both copies); Trump ring 8, freshmen list 7, Brook Lopez opinion 7, Jazz winners/losers 7 passed. |
| + descriptions, rubric, format rules | 33/35 | 26/27 | Only miss: Ayesha Curry's Instagram "leak" of the Curry return (second-hand) scored 8. Category misses: Hezonja back in rotation → `injuries`; a quote-driven Doncic piece → `games` (both dropped). |

## Lessons
- The 4B model follows explicit negative descriptions ("not donations", "not mock drafts") well; a bare
  category name is not enough.
- With the rubric, opinion/list pieces fall to 0-4 and mostly go to `discard`, which is the desired outcome.
- Second-hand versions of a story still score as the story itself. Entity grouping (ADR 013) does not catch
  the Ayesha Curry case (only {Warriors, Curry} shared with the ESPN report, too weak to merge safely), so the
  fix belongs to the editor (a second-hand cue in the prompt) or a later semantic dedup.
- Re-run the set after any change to `editor.md`, area descriptions or `editor_instructions`, and after a model change.
