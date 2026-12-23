# Morning runs review (2026-12-16 → 2026-12-18)

_Written 2026-12-18._ Purpose: the observation window agreed in STATUS (2–3 mornings before touching the verifier
prompt or the ensemble, ADR 005).

## Runs

| Run | Evaluated | Totals in `output/` after publish |
|---|---|---|
| 2026-12-16 21:23 | 7 | 17 ready, 6 needs_review |
| 2026-12-17 07:30 | 27 | 20 ready, 9 needs_review |
| 2026-12-18 07:30 | 50 | 27 ready, 7 needs_review (3 of the ready are `approved_manual`) |

All stages succeeded every day; ~45 min per run. One fact dropped on 12-18 because the facts model translated the
evidence instead of copying it («Doncic... finished with 42 points…» given as Spanish text); the literal-evidence
check did its job.

## The 7 open `needs_review` drafts

| Story | Writer | Reason | Verdict on the flag |
|---|---|---|---|
| 327 | recap | length gate: 84 words (range 120–500), sheet has 5 facts | true: lean sheet |
| 362 | recap | length gate: 110 words, sheet has 18 facts | true, but the writer is short with enough facts |
| 379 | recap | length gate: 88 words, sheet has 12 facts | same as 362 |
| 333 | recap | A quote: «No importa lo que se me ponga delante de mí» | **false**: it is the sheet's `factual_headline` (t1), copied verbatim; A only searches `quotes` |
| 367 | analyst | A quote: «…máximo anotador de los tiempos…» | **true**: the writer dropped «todos» from q1's translation; 2 correction attempts did not fix it |
| 367 | analyst | B #3 (coach Jordan Ott), B #26 (Maluach, road trip) | **false**: the reasons themselves cite the supporting facts (k16, k13/k15) |
| 433 | analyst | B #3 «capitán de los Knicks», B #5 TIME award | **false**: f4 says «capitán de los New York Knicks» and «TIME … Atleta del Año» |
| 123 | market | B #1 «bloqueo con la Euroliga», B #2 date of the plans | plausible (old, 2026-12-10) |

Summary: of 6 recent drafts, 3 are the length gate, 1 is a real quote error, and 3 verifier flags (A on 333,
B on 367 and 433) are false alarms. Every B false alarm has the same shape: the sentence combines two facts (often
S + K) and the 4B verifier marks it `unsupported` while its own reason names the supporting ids.

## Side findings
- KB tagging: «Michael Jordan» in story 433 pulled K facts for **DeAndre Jordan** (k17/k18, Pelicans), i.e. a bare
  surname alias matched inside another person's name. Harmless here (the writer did not use them), but it adds
  noise to K facts and can mislead the writer. See `known-limits.md`.
- Manual approval overwrites `drafts.report` (ADR 027 gaps): for the 3 `approved_manual` drafts the DB no longer
  says why they were `needs_review`; the `.report.md` files still do.

## Candidate fixes
1. **A, headline quotes:** accept a quoted span that appears in `factual_headline` (t1) — deterministic, small.
   **Done 2026-12-18** (ADR 017 amendment).
2. **B, multi-fact sentences:** flag rule in code: if the verdict is `unsupported` but every cited id exists and
   the reason does not name a contradiction/missing item, downgrade to a warning; or prompt change telling the
   verifier that a sentence may combine several facts. This is the "better verifier prompt" item.
   **Done 2026-12-23**: second look at each flagged sentence on its own + prompt rule (ADR 018 amendment).
3. **Writer length:** 362/379 are short with 12–18 facts, so the cause is the writer, not the sheet. Options: stronger
   minimum in the recap prompt, or one retry with a "too short, use more facts" hint before `needs_review`.
   **Done 2026-12-23**: one retry in `write` when the sheet has ≥ 10 facts (ADR 016 amendment).
4. **Quote fidelity:** when A finds a quote close to a sheet translation (edit distance small), replace it with the
   sheet text deterministically instead of asking the model again. **Done 2026-12-18** (`repair_quotes`, ADR 017
   amendment).
