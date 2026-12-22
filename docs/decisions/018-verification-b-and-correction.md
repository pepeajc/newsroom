# 018 — Verification B, correction loop and trap battery

Status: accepted (2026-12-10). Implements PLAN §6 "Verification B" and "Correction" on top of ADR 005 and 017.

## Decision
- `src/verifier_b.rs`: code splits the draft into numbered sentences (headline, paragraphs, bullets, table rows; `##`
  sub-headings, table separators and blank lines are skipped; initials and `Jr.`-style abbreviations do not end a
  sentence). `models.verifier` (qwen3.5:4b, temperature 0, JSON Schema `format`) returns one item per sentence:
  `reason` first, then `verdict` (`supported`/`unsupported`/`contradicted`) and `fact_ids`.
- The verifier reads the sheet with `team`, `scope`, `kind`, attribution and K dates per fact, so team swaps and
  season↔game scope swaps are visible. The event date is declared a fact in the prompt.
- Amendment (2026-12-14): the sheet's `factual_headline` is also sent, as `TITLE t1: …`, and the prompt says the draft
  title is supported when it says what TITLE says (translation or shortening allowed) without adding claims, naming `t1`
  (and the facts it restates) in `fact_ids`. Before this, B saw only the facts, so a faithful title that was not literally
  one of them (e.g. the English headline of a Spanish draft) was flagged as "not in the fact sheet".
  `t1` counts as a known id only when the sheet has a headline; the first attempt at this amendment sent the headline
  without an id and the battery caught the consequence (`supported` with no ids ⇒ flagged), see
  `docs/notes/verifier-headlines.md`.
- Amendment (2026-12-14, event date id): the event date travels as `DATE d1: …` and counts as a known id only when the
  sheet has one. It is the same defect as the title: a sentence that only states the event date had no id to name, and a
  `supported` verdict without an id is flagged (battery case `clean_recap`, measured 2026-12-14).
- Amendment (2026-12-14, label rows): `split_sentences` drops the header row of a Markdown table (a `| … |` line
  immediately above a `| :--- |` separator). It is a label row, not a claim: story 308's "Jugador · Puntos (Denver) · …"
  was flagged as an unsupported sentence and cost a rewrite round. Verification A still reads the whole body, so the
  header's numbers and names stay checked; only the verdict request to B skips the row. A `|` line with no separator
  below it is still a sentence (unit test), so the skip cannot hide an invented table sentence.
- Code decides, not the model: a sentence is **flagged** if its verdict is not `supported`, if the model skipped it, or
  if `supported` names no fact/quote id of the sheet (unknown ids are dropped).
- Pass rule: no Verification A issue and flagged sentences ≤ `[verification] max_unsupported_claims`.
- Correction loop (`verify`): on failure the writer is called again (`writer::rewrite`: same persona/skills/sheet + the
  previous draft + the concrete problems) up to `writer_retries` times, then the draft is `needs_review`.
- Output: `drafts.verification` (`verified`/`needs_review`), `attempts`, `report` (JSON: issues + sentence results),
  front matter `verification:` rewritten, `<draft>.report.md` next to the draft. `--no-llm` = A only, nothing stored.
- Trap battery `tests/eval/nba/verifier.toml` (+ `verifier_sheet.json`): `verify --area nba --labelled <file>`.
  Cases: altered stat, altered score, wrong team, season↔game scope swap, invented quote, unattributed rumour,
  rumour presented as fact, invented context, an evaluation added to the title, plus 2 clean drafts.
- Headline battery `tests/eval/nba/verifier_headlines.toml` (+ `verifier_headlines_sheet.json`): one clean draft whose
  title uses words of the sheet headline that no fact states, and the same body with an invented qualifier in the title.

## Results (2026-12-10)
- Battery: 8/8 traps caught (A: stats, score, quote, rumour attribution; B: wrong team, scope swap, rumour as fact,
  invented context), 0/2 false alarms after declaring the event date a fact in the prompt.
- Live drafts: ~100 s per verification call; a draft with one retry takes ~5 min.

## Consequences
- A 4B verifier is literal and sometimes flags editorial connective sentences; with `max_unsupported_claims = 0`
  that means retries and `needs_review` (accepted in ADR 005). Revisit the ensemble in Phase 8 if too noisy.
- `verify` re-checks only `pending` drafts unless `--all`; every run with the LLM overwrites the stored report.

## Amendment 2026-12-22 — table rows and initials
A table row reached B as "Cooper Flagg · 48 · 7 · 8", with no column names, so the judge flagged it ("format is
non-standard") although the numbers matched the sheet. Rows are now expanded with their header ("Cooper Flagg ·
Puntos: 48 · Rebotes: 7 · Asistencias: 8"): a checkable sentence instead of a skipped one, so table numbers still get a
verdict. Initials such as "P.J." or "A.J." no longer end a sentence.

