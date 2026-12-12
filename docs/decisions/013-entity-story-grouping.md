# 013 — Story grouping by KB entities (second tier) and mutually confirming ambiguous terms

- **Date:** 2026-12-09
- **Status:** accepted

## Context
ADR 007 groups stories by title tokens and deferred cross-language grouping to the KB. The step was tuned on
236 real NBA titles (2026-12-02 → 09, 5 sources, en + es), replaying them in insertion order with and without
entities. Bare surnames and team nicknames are ambiguous aliases (ADR 010), so many headlines had too little
context: "Los Spurs pierden sin Wembanyama" tagged nothing.

## Decision
- **Ambiguous terms may confirm each other** (`AliasIndex::scan`, after the anchor pass): a leftover candidate
  counts if another, different leftover term names that same single card ("San Antonio … Spurs") or a card
  related to it on the date ("Spurs … Wembanyama"). Skipped: terms separated only by whitespace (likely one
  person without a card, "Magic Johnson") and repeats of the same term. 9 of the 18 titles with ≥ 2 unresolved
  terms now resolve, all correctly.
- **Two tiers in `Db::store_item`**: tier 1 is ADR 007 unchanged (tokens, ±48 h). Only if it finds nothing,
  tier 2 (`dedup::same_event`): same story ⇔ **≥ 2 shared teams or ≥ 3 shared entities**, against articles
  dated within **±24 h** (`ENTITY_WINDOW`); the most shared entities wins. Entities come from the title on the
  new item's date (`kb::Tagger`), computed on the fly: no migration.
- `fetch` builds the tagger when `kb/<area>/` exists; otherwise grouping is tokens only.

## Alternatives considered
- Player + their team as enough: {Warriors, Curry} is shared by the return report, a trade piece, "anything is
  possible", the Ayesha Curry leak…; {Lakers, Doncic} by a recap, a usage-rate piece and a "message for haters".
  It would merge different stories, and a wrong merge hides a story (ADR 007).
- 48 h window for tier 2: previews arrive 31–35 h before the recap ("Hawks will be shorthanded…" →
  "Celtics beat Hawks"), and the same teams can meet twice in a few days. The furthest true pair seen was 21 h
  (Spanish morning recap ↔ ESPN).
- Entities in summaries too: more recall but more noise (summaries name other games); titles first.

## Consequences
- Replay: 8 new merges, all the same game or event, 2 across languages (Grizzlies–Blazers es↔en,
  Marca's Knicks–Wizards recap joining 10 English pieces); 0 wrong merges seen. Tier 1 results unchanged.
- One game ≈ one story: a game-day gamethread or same-day preview joins the recap. Since the editor never
  re-evaluates a judged story (ADR 008, later joiners become `grouped`), a recap arriving after its preview was
  judged is not scored again. Acceptable while previews score low; revisit if recaps go missing.
- Misses remain: one team + one player across languages ("Tatum lleva a los Celtics…" ↔ "Tatum… Celtics'
  NBA Cup win"); two-team stories that are not a game (a trade) within a day of their game would merge.
- **Not achieved**: the Ayesha Curry second-hand item (editor eval) shares only {Warriors, Curry} with the ESPN
  report, both in English: no safe deterministic rule groups them. `evaluate --labelled` scores items one by one,
  so its results do not depend on grouping. Fix belongs to the editor (second-hand cue) or a later semantic dedup.
- Existing stories in `data/news.db` keep their grouping; the rule applies to new fetches.

## Amendment (2026-12-12): a team nickname confirmed by the opposing team
Found in the first live `run`: "Celtics stifle listless Spurs… Tatum named MVP" tagged only the Celtics (`Spurs` is an
ambiguous nickname, no related mention on the date), so two stories about the same final were never grouped.
- New rule in `AliasIndex::scan` (`team_opponent_confirms`), after the mutual-confirmation pass: a leftover ambiguous
  term with a **single candidate that is a team** counts when the text already mentions **another team**
  unambiguously (two teams in one headline ≈ their game). Skipped when the next word is capitalised ("Magic Johnson").
- Replay on the 333 titles in `data/news.db`: 29 headlines gain the second team, all correct (e.g. "Lakers survive late
  chaos to finally snap Thunder curse" now has Thunder); no wrong tag seen.
- Known side effect: a two-team story that is not a game (the Nets–Pelicans trade) tags both teams, as ADR 013 already
  warned. Title-case headlines ("Spurs Beat Celtics") are skipped by the capitalised-next-word guard (recall loss).
