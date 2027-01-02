# Verification incidents

Every error that reaches a reader (or the review queue) is an **incident**: we fix the layer that should have caught
it and add a regression case so it cannot come back. Report it to the agent with the draft (story id, day, wrong
sentence) — `/verification-incident` runs the procedure below.

## Procedure
1. **Locate**: draft in `output/<area>/<day>/`, fact sheet in `fact_sheets` (DB), report next to the draft.
2. **Classify the layer that failed** (one incident can fail several):
   - *Facts* (the sheet is wrong or lossy) → rule in `system_prompts/facts.md` or a drop rule in `facts.rs`.
   - *Writer* (the sheet was right, the draft changed it) → rule in `system_prompts/faithfulness_rules.md`.
   - *Verification A* (deterministic) → a new check or a tighter one in `verifier.rs`, with a unit test.
   - *Verification B* (LLM said "supported") → sharpen `system_prompts/verifier.md`.
3. **Regression case**: a trap in `tests/eval/nba/verifier.toml` (update the counts in
   `labelled_batteries_are_well_formed` and `verifier-followups.md`), plus a unit test for any new A check/drop rule.
4. **Log it** below (one entry, newest first) and mention it in `docs/STATUS.md`. A new rule that changes behaviour
   gets an ADR amendment (017 for A, 018 for B, 014 for facts).
5. Reject or fix the live draft in the dashboard (already-sent digests need a manual correction).

Prefer deterministic fixes (A, facts drops) over prompt wording: prompts lower the rate, code removes the class.

## Log

### 2027-01-01 — story 739 (recap, 2026-12-23, delivered): "Para los LA Clippers, Rui Hachimura anotó 23 puntos"
- The box score said Denver Nuggets (traded 2026-12-17). Same class: story 1100 (`verified`) lists Jordan Poole among
  Portland's scorers (source: Brooklyn). 11 stored box-score facts had their team overwritten.
- Failing layer: **facts**. `reconcile_teams` replaced the right team with the one of a card dated 2026-12-08; the
  verifiers compare with that same sheet and KB, so they could not see it. The roster report of 2026-12-29 listed most
  of these players and had not been applied.
- Fix: the team the source states wins (ADR 014 amendment 2027-01-01). 16 cards updated from
  `kb/_proposals/nba/done/card-updates-2027-01-01.patch`.
- Regression: unit test `a_team_stated_by_the_source_wins_over_an_outdated_card` and a case in the KB team check test.
  No battery trap: the sheet itself was wrong, which a draft-versus-sheet trap cannot express.

### 2026-12-18 — story 568 (recap, `verified`): Klay Thompson "por los Clippers", "45/50"
- Draft: «Por los Clippers, Klay Thompson anotó 14 puntos con una efectividad de 45/50, encestando 4 de sus 8 intentos
  de triple.» Thompson plays for Miami (KB card; the fact itself had `team: Miami Heat`). Source (SI): "14 points on
  45/50 shooting splits" = FG%/3P%/FT% percentages.
- Two failures: (1) **writer** moved the player to the opponent after opening the sentence with "Por los Clippers,";
  **B** said "supported" because the numbers matched f7/f8 and it did not compare the team; A had no team check.
  (2) **facts** kept "shooting splits" as a literal number; the writer then read it as makes/attempts (45 of 50 shots
  is impossible for 14 points; nothing checked plausibility).
- Fixes: A `Check::Team` (opening "Por <team>," must be the team of every sheet subject named in the sentence;
  mid-sentence "por X" ignored: "traspaso por Zubac"); facts drop any fact whose evidence mentions "splits";
  rules 10–11 in `faithfulness_rules.md`, team test + ratio meaning in `verifier.md`, `facts.md` rule.
- Regression: trap `por_team_swap` (battery now 10 traps + 2 clean), unit tests `por_team_must_be_the_players_team_in_the_sheet`
  and `shooting_splits_are_dropped`.
- Second net (same day): A also asks the KB (`check_teams_kb`): the team after an opening "Por …," must be a
  `plays_for` team of every KB player named in the sentence on the event date (players without that relation are
  skipped). Running it on the real draft showed the sheet check alone had **missed** the incident: the game fact's
  subject was "Miami Heat vs LA Clippers", so "Clippers" looked like a person's name; a phrase that names one of the
  sheet's teams is now never taken for a person. Both checks flag story 568 (`verify --story 568 --all --no-llm`).
- Still open: the KB check needs the player's `plays_for` card to be current (weekly roster check, ADR 012), and
  only covers the opening "Por X," form; other ways to misplace a player ("X, de los Clippers") rely on B.

## Audits
`verify --area nba --all --audit [--model cloud:<id>]` runs A + B on every non-final draft and prints the findings;
it never repairs, retries or stores anything (a failing draft prints `audit: ERROR` and the run goes on).

### 2026-12-20 — 40 drafts, A (with the new team checks) + `cloud:@cf/openai/gpt-oss-120b`
No second Klay-type error found. 6 flagged, none a new draft error: 367 (known quote, `needs_review`); 513 and 301
(sentences backed by K/S facts, judge false alarms); 498 (`P.J.` split the sentence: splitter artefact); 549
(a conditional "if Flagg scores 30…" judged "supported" but flagged); **514 is a sheet error, not a draft error**: the
facts model gave Cooper Flagg `team: 76ers` (he plays for Dallas; the writer wrote Mavericks, the judge flagged the
disagreement with the sheet). Fixed the same day: see ADR 014 amendment (`facts::reconcile_teams`).

### 2026-12-22 — story 628 (analyst, 2026-12-21): "Los Sixers vencieron a los Bulls por 128-107"
Found when the table-row fix made B's real verdicts visible (the earlier flags were table false alarms that hid it). The
article (Marca) says Flagg's 48 points came "en la victoria sobre los Bulls por 128-107", i.e. Dallas; the facts model
wrote fact f1 with subject Sixers, picking the team of a nearby sentence about a rebound edge. Not published: it was
`needs_review`. Failing layer: facts (team subject of a game result). The player-team reconcile (ADR 014) does not
cover team subjects. Fixed: `facts::drop_foreign_results` (ADR 014 amendment). Not caught still: a wrong winner when one of the two teams is the story's own.
Not published by luck: the analyst draft was `needs_review`, but the explainer of the same story passed and went out in
the 2026-12-21 digest (the B judge accepted the sentence). Both drafts rejected by hand 2026-12-22.


### 2027-01-02 — errors found while reading the length-only `needs_review` drafts
None published: all were held for being short. The verifier accepted each sentence, because the sheet says the same.
- **1067** (analyst and explainer): "118-85". The source (Marca) printed 85-118; the ESPN box score, stored as another
  story (1101), says 128-85. Failing layer: source. Idea: compare a final score in a sheet with the stored box score.
- **1067**: "el partido número 127 de su carrera". Marca: "Fue el número 127 de su carrera en temporada regular", about
  the triple-double. Failing layer: facts (lost antecedent).
- **1071** (analyst): headline "en su cumpleaños"; the source says the eve of it. Failing layer: facts
  (`factual_headline`, which has no evidence check).
- **379** (recap): "vencieron 111-120"; the evidence says 120-111. Failing layer: facts; the number check accepts a
  score in either order. Idea: in "X vencieron A-B" the first number must be the higher one.
Status: the two scores are **fixed** (2027-01-02, ADR 038, `src/scores.rs`; regression tests there). **Open**: the lost antecedent of
1067 and the headline of 1071.
