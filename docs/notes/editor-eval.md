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
| Run before step 8 re-check (same prompt, qwen3.5:4b) | 32/35 | 26/27 | Ayesha scored 9, PASS. Hezonja (7, `injuries`) passed. Category noise between runs: the 4B model varies by about one item. |
| + second-hand rule in `editor_instructions` (ADR 013 follow-up) | 32/35 | 27/27 | Ayesha scored 5 → dropped. Porzingis trade report (attributed, SI) kept at 7; a first, broader wording dropped it to 5 and was narrowed. |

## Lessons
- The 4B model follows explicit negative descriptions ("not donations", "not mock drafts") well; a bare
  category name is not enough.
- With the rubric, opinion/list pieces fall to 0-4 and mostly go to `discard`, which is the desired outcome.
- Second-hand versions of a story scored as the story itself. Entity grouping (ADR 013) does not catch the
  Ayesha Curry case (only {Warriors, Curry} shared with the ESPN report, too weak to merge safely), so the fix is
  the editor's second-hand rule: posts or TV appearances by people close to a player score ≤ 5 unless the team
  or a named reporter confirms. The rule is scoped to those people; a broad "not a journalist" wording also
  dropped a real attributed trade report.
- Ayesha lands at 5, one point from the drop threshold: fragile. Watch it on the next re-run.
- Re-run the set after any change to `editor.md`, area descriptions or `editor_instructions`, and after a model change.
