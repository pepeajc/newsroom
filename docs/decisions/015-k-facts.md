# 015 — K facts: KB knowledge injected as deterministic facts

- **Date:** 2026-12-09
- **Status:** accepted

## Context
PLAN §5 step 4 and §6: the writer sees only S (article) and K (KB cards). ADR 014 left the sheet S-only.

## Decision
- `src/kfacts.rs` (no LLM), called by `facts::one` after the S facts are checked. Entities come from the same
  scan as `fact_sheets.entities`, on the sheet's `event_date` (else the publication date).
- Budgets from `[kb]`: the `max_cards_per_story` most mentioned cards (ambiguous-by-context last) and
  `max_k_chars` characters of fact text. Order of priority, so the budget cuts the least useful first:
  1. 1–2 hop relation paths between mentioned entities valid on the date ("A plays for T; T coached by B");
  2. each card's own relations valid on the date (no inverses, so a team does not list its whole roster);
  3. each card's dated bullets (`- (date) text [source: …]`); bullets dated after the story are skipped
     (the card may have been edited later), bullets without a parseable date are ignored.
- K facts have `origin: "K"`, `id` `k<n>` (numbering continues after the S facts), `entity` (card id), `date`,
  `source_url` `kb:<card id>`, `kind: "datum"`. Evidence: the full bullet line including its `[source: …]`, or
  `card: kind -> target [span]` for relations. Text stays in the card's language (English); the writer translates.
- A 1-edge path between two entities is skipped when a card's own relation already states that pair, so the
  same fact is not given from both sides ("T has player P" / "P plays for T").
- Relation text is generic (`kind` with `_` → space): the code knows no relation names.
- S wins over K (PLAN §5 step 5): not resolved here; the contradiction check belongs to the verifier/proposals.

## Consequences
- Sheets created before this step have no K facts (re-running `facts` skips them; delete the row to rebuild).
- Evidence of K facts is checked at the verifier against the cards, not against the article.
