# 014 — Facts agent: checks in code, nothing the model says is trusted

- **Date:** 2026-12-09
- **Status:** accepted

## Context
ADR 005 chose the facts model (gemma4-26b-a4b) and its rules after the Phase 0 benchmark, whose checks lived in
`scripts/bench/bench.py`. Phase 6 step 1 moves them into the pipeline (PLAN §1 step 7, §6 "Facts").

## Decision
- `src/facts.rs` + `system_prompts/facts.md` (templated with the area name and output language). `facts --area <id>
  [--limit N]` processes approved articles without a sheet, best score first: body download through the fetcher
  (source `body_selector` from the area config) → `articles.body`, state `has_body` → entity ids from the KB
  (`Tagger::entity_ids`, stored in `fact_sheets.entities`) → one Ollama call (JSON Schema, temperature 0.1,
  `num_predict` 3500) → `build_sheet` → `fact_sheets` row, state `has_facts`. Any failure keeps the state and
  fills `articles.error`, so the next run retries.
- **Elided evidence (amendment 2026-12-10):** the model often wrote `part A ... part B`, which is never a
  literal span (it cost the Jordan sheet its key fact, "donated $20 million"). `facts::evidence_in` now accepts
  up to 3 fragments split on `...`/`…` when each is literal, at least 4 characters, in order, and the whole lies
  within 400 characters; the prompt also asks not to skip words. The drop reason now shows the rejected evidence.
- The body sent is cut to 12 000 characters at a paragraph boundary; evidence is checked against what was sent.
- **Deterministic checks** (ported from the benchmark, `norm`/`norm_span` and number variants `28.5`/`28,5`,
  `1,000`/`1.000`, number words): a fact is **dropped** if its evidence is shorter than 4 or longer than 200
  characters, is not a literal span of the article, if its kind is unknown, if a statement or rumour has no
  attribution, or if a number of its text is absent from the article. A number present in the article but not in
  the fact's own evidence **flags** the fact (`numbers_outside_evidence`) for the verifier. Quotes must be literal
  and have a translation. Caps: 20 facts, 6 quotes.
- **Ids and URLs are assigned by code** (`f1…`, `q1…`, `source_url`); the schema has no `id`.
- **`event_date`** is kept only if it is a real date between 7 days before and 2 days after the publication date;
  otherwise `None` (a wrong date is an invention, a missing one costs a "recently"). Resolving it from weekday
  words in code (ADR 005) is left for when real sheets show the model getting it wrong.
- A sheet with zero surviving facts is not stored (error, retried).

## Alternatives considered
- Trust evidence the model flags itself — the benchmark showed paraphrased and fabricated evidence.
- Keep the model's ids — the MoE model returned empty ones (ADR 005).
- One sheet per article instead of per story — the editor already picks one representative (ADR 008); other
  sources of the story could enrich the sheet later (Phase 8).

## Consequences
- The sheet is S-only until step 2 adds K facts (`origin: "K"`).
- `fact_sheets.dropped_facts` records how much the model invented; watch it per model.
- Evidence matching is normalised substring, so a literal span with a different dash or quote style still passes.

## Amendment 2026-12-21 — team of a fact checked against the KB
The facts model sometimes files a player under the wrong team (story 514: Cooper Flagg under the 76ers; the writer
happened to write the right team). After the sheet is built, `facts::reconcile_teams` compares each S fact's `team`
with the `plays_for` relations of its subject on the event date: only when the subject is exactly one KB player with
such relations and `team` is a KB team that is none of them. One KB team: the field is corrected (printed as
`team fixed`). Several: the fact is dropped (nothing says which is meant), reason recorded in `dropped`. Subjects or
teams the KB does not know are left alone. Verification A's team checks (ADR 017) stay as the second layer.

## Amendment 2026-12-22 — game results between foreign teams
Story 628: the facts model wrote "Los Sixers vencieron a los Bulls por 128-107" in a story about Cooper Flagg (the
article said "en la victoria sobre los Bulls"; the winner was Dallas). A rule on the evidence was tried and dropped:
over 39 stored result facts it would have discarded 11, mostly correct ones (the correct 595, "128-107 win", has the same
shape as the wrong one). `facts::drop_foreign_results` uses the KB instead: a game-result fact (score + victory verb)
naming two KB teams is dropped when neither is a `plays_for` team of the KB players the sheet's S facts are about on the
event date. Nothing is judged when the sheet has no such player. Over every stored sheet it drops exactly one fact, the
628 one. Limit: it does not catch a wrong winner when the story's team is one of the two (Dallas–Bulls written as
Bulls beat Dallas); the box score of the same game would be needed for that.

## Amendment 2027-01-01 — the source's own team wins over the KB
`reconcile_teams` trusted the KB without condition, so a card older than a trade overwrote a correct team (story 739: the
box score said "Rui Hachimura (Denver Nuggets)", the sheet was "fixed" to the Clippers and the chronicle went out wrong).
`facts::stated_teams` reads every literal `Name (Team)` of the article (exact team name, one team per player) and that
team wins: the fact keeps or gets it, the K facts that tie the player to the outdated team are dropped, and
Verification A's KB team check skips the player. Each contradiction is printed as `KB outdated: …` in the run log.
Replayed over 317 stored bodies: 22 contradictions, all real trades; none left once the cards were updated in a copy.
Limit: prose that names the new team without brackets ("Davis, now with Golden State") still follows the KB, so the
weekly roster report (ADR 012) must be reviewed the same week.
