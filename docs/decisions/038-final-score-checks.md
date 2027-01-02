# 038 — Final scores are checked in code: order and box score

- **Date:** 2027-01-02
- **Status:** accepted
- **Related:** ADR 014 (fact sheet), ADR 017 (Verification A), ADR 031 (box scores)

## Context
The verifier model accepts a wrong score when the sheet has the same one. Story 379 said "vencieron 111-120" (the
evidence: 120-111), and 1067 "118-85" (the source printed 85-118; the stored box score says 128-85). Both drafts were held
only for being short (`docs/notes/verification-incidents.md`).

## Decision
`src/scores.rs`, no model involved, two rules on one sentence:
- **Order** (`winner_first`): after a winning word ("vencieron", "victoria", "a favor de"…) the higher number goes
  first. Only with one single score, both numbers ≥ 50 (below, it may be a season record), and no losing word or partial
  score ("al descanso", "cuarto").
- **Box score** (`contradiction`): a result between two KB teams must have the points, and for "A vencieron a B" the
  winner, of the stored final game between them. Judged only when the sentence names exactly two teams and one single game
  fits: up to 3 days before the sheet's date, or the day the sentence states (or the one before).

Where they run:
- `facts`: the order is fixed in the fact and the headline (same data, the evidence stays); a fact against the box score
  is **dropped** and logged (`result dropped: …`). A wrong headline is only logged.
- `verify`: both are issues of Verification A (`Check::Score`): one rewrite, then `needs_review`.

## Alternatives considered
- Replace the wrong score with the box score's: the fact would no longer match its evidence; the chronicle of the game
  already carries the right one.
- Flag sentences that name one team ("los Spurs ganaron 94-84"): which game it is would be a guess.

## Consequences
- Replay on the stored data (65 final games, 2109 sheet texts, every non-final draft): order fixed in 379, 836 and 913,
  box score against 1067, drafts flagged 379 and 1067 (two); no false alarm.
- A bent score would be caught in 60 texts only: most need a second team in the sentence or a stored game (box scores
  exist since 2026-12-22). If the box score arrives after the sheet, only `verify` can see it.
- The words are Spanish, the language of sheets and drafts; another output language needs its own list.
- A story whose main result is dropped is written without it.
