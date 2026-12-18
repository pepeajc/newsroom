# 029 — Duplicate guard in the daily selection

- **Date:** 2026-12-18
- **Status:** accepted
- **Related:** ADR 007/013 (story grouping), ADR 008 (editor and daily selection), `semantic-dedup` branch

## Context
The 2026-12-18 digest carried two drafts about the same event: stories 518 ("Raptors lose Kawhi for at least 2
months…") and 530 ("Kawhi Leonard injury: Raptors star to miss two more months…"), both `injuries`, score 9,
approved in the same pass. Neither grouping tier merged them: titles share few tokens (ADR 007) and a single
player + his team is below the entity rule on purpose (≥ 2 teams or ≥ 3 entities, ADR 013). The embedding tier of
the `semantic-dedup` branch was measured on this pair: cosine 0.74 and 0.67 against a calibrated floor of 0.80
(0.75 already merged different stories), so merging that branch would not have fixed it.

## Decision
- The daily selection (`editor::choose`) skips a waiting candidate that is the **same single-subject event** as an
  item approved earlier (this pass, or in the last 48 h): same editor **category**, published within
  `ENTITY_WINDOW` (24 h) and `dedup::same_subject_event`: ≥ 2 KB entities in common, at least one not a team.
- Entities are read from title **and RSS summary** (a bare "Kawhi" is not an alias; the summary names him).
- The skipped article becomes `discarded` with `skip_reason = "duplicate event of approved '<title>'"` and uses no
  slot, so the next best story takes it. It happens before `facts`, saving the ~5 min of model time.
- Without a KB for the area the guard is off (every candidate is distinct).

## Alternatives considered
- Merge `semantic-dedup` — measured below its threshold for this pair; lowering the threshold merges unrelated
  stories (docs/notes/semantic-dedup.md). Still useful for paraphrased/cross-language titles; independent.
- Relax ADR 013 to "one player + team" at grouping time — the ADR documents why it merges different stories.
  Here the extra constraints (same category, same selection) make it safe; grouping stays as is.
- Dedup at digest time — too late: the facts/write/verify work is already spent.

## Consequences
- Two genuinely different same-category stories about the same player within 24 h (e.g. an injury report and a
  separate return date piece) lose the second one to the first. The skip reason keeps it auditable; the
  article can be re-evaluated by resetting its state if it was a false positive.
- Does not repair existing pairs: reject the extra draft from the dashboard (ADR 027).
- Replay on 2026-12-18: 518/530 detected (entities {Raptors, Kawhi}); 513 (Kawhi, `trades`) untouched.
