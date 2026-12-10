# 018 — Verification B, correction loop and trap battery

Status: accepted (2026-12-10). Implements PLAN §6 "Verification B" and "Correction" on top of ADR 005 and 017.

## Decision
- `src/verifier_b.rs`: code splits the draft into numbered sentences (headline, paragraphs, bullets, table rows; `##`
  sub-headings, table separators and blank lines are skipped; initials and `Jr.`-style abbreviations do not end a
  sentence). `models.verifier` (qwen3.5:4b, temperature 0, JSON Schema `format`) returns one item per sentence:
  `reason` first, then `verdict` (`supported`/`unsupported`/`contradicted`) and `fact_ids`.
- The verifier reads the sheet with `team`, `scope`, `kind`, attribution and K dates per fact, so team swaps and
  season↔game scope swaps are visible. The event date is declared a fact in the prompt.
- Code decides, not the model: a sentence is **flagged** if its verdict is not `supported`, if the model skipped it, or
  if `supported` names no fact/quote id of the sheet (unknown ids are dropped).
- Pass rule: no Verification A issue and flagged sentences ≤ `[verification] max_unsupported_claims`.
- Correction loop (`verify`): on failure the writer is called again (`writer::rewrite`: same persona/skills/sheet + the
  previous draft + the concrete problems) up to `writer_retries` times, then the draft is `needs_review`.
- Output: `drafts.verification` (`verified`/`needs_review`), `attempts`, `report` (JSON: issues + sentence results),
  front matter `verification:` rewritten, `<draft>.report.md` next to the draft. `--no-llm` = A only, nothing stored.
- Trap battery `tests/eval/nba/verifier.toml` (+ `verifier_sheet.json`): `verify --area nba --labelled <file>`.
  Cases: altered stat, altered score, wrong team, season↔game scope swap, invented quote, unattributed rumour,
  rumour presented as fact, invented context, plus 2 clean drafts.

## Results (2026-12-10)
- Battery: 8/8 traps caught (A: stats, score, quote, rumour attribution; B: wrong team, scope swap, rumour as fact,
  invented context), 0/2 false alarms after declaring the event date a fact in the prompt.
- Live drafts: ~100 s per verification call; a draft with one retry takes ~5 min.

## Consequences
- A 4B verifier is literal and sometimes flags editorial connective sentences; with `max_unsupported_claims = 0`
  that means retries and `needs_review` (accepted in ADR 005). Revisit the ensemble in Phase 8 if too noisy.
- `verify` re-checks only `pending` drafts unless `--all`; every run with the LLM overwrites the stored report.
