# 017 — Verification A: deterministic draft checks

Status: accepted (2026-12-10). Implements PLAN §6 "Verification A".

## Decision
- `src/verifier.rs::check_draft(body, sheet, glossary, switches)` returns `Issue { check, item, detail }`.
- The draft is checked against **what the writer saw** (`writer_view`: fact text, subject, team, attribution, quotes,
  headline, event date) plus the area glossary and `allowed_vocabulary`; evidence and article text are not used.
  Stricter than "S/K": a number only in the article but not in the sheet cannot have come from the writer's input.
- Numbers: every spelling accepted (`28.5`/`28,5`, `1.000`/`1,000`, number words 0–20 en/es, scores in either order);
  date parts of `event_date` and K-fact dates are allowed. Derived numbers (sums, ages computed) are flagged on purpose.
- Quotes: text in `"…"`, `“…”`, `«…»` of ≥ 4 words must match a sheet quote (original or translation, containment either way)
  or be quoted inside a fact text. Shorter spans are terms, not quotations.
- Proper nouns: a capitalised word that is not sentence-initial must appear (accent/case-folded) in the sheet or glossary.
- Rumours: if most significant words (≥ 5 chars) of a `rumour` fact appear in the draft, the attribution's words must too.
- Switches `check_numbers`, `check_quotes`, `check_proper_nouns` from `[verification]`; the rumour check is always on.

## Consequences
- False alarms are possible (e.g. proper nouns the writer spells differently); accepted, they cost one retry (ADR 005).
- Calibrated on the 4 live drafts: 0 false alarms after accepting quotes embedded in fact texts.
- Translation fidelity of quotes and everything non-literal is left to Verification B.

## Amendment (2026-12-14): KB names and the length gate
- Proper nouns also come from the area KB (`kb_vocabulary` in `src/verifier.rs`): card names, aliases and nicknames,
  accent/case-folded. A nickname the sheet does not carry ("Wemby", alias of `victor-wembanyama`) is no longer a false
  alarm — story 309 was `needs_review` because of it. The check still catches names the KB does not know. A missing area
  KB (the KB data is local, ADR 011) is not fatal: it narrows the vocabulary to the sheet and prints a warning.
- Length: a draft outside its writer's `word_range` cannot be `verified`, even with no issue and no flagged sentence. The
  report gets a `## Length` section and `verify` prints the count, so `publish` leaves it in `needs_review` (story 301,
  128 words against the recap range 150–500). It is **not** retried: faithfulness rule 6 forbids padding a short draft,
  so the human decides (lower the range, give the writer more facts, or publish anyway).

## Amendment (2026-12-18): headline quotes and deterministic quote repair
- A quoted span found in the sheet's `factual_headline` passes, like one quoted inside a fact text (story 333: the
  headline quoted the player and the recap reused it; q4 had a shorter version).
- **Quote repair** (`repair_quotes`): before each verification pass of `verify` (with the LLM), a quotation the check
  rejects that is ≥ 6 words and within one word in eight (min. one) of a stretch of a sheet quote (original or
  translation; word-level edit distance, free start/end) is replaced by the sheet's own words, keeping the span's closing
  punctuation. Copying the sheet can only make the draft more faithful, and it saves a writer retry that often fails
  (story 367: "máximo anotador de los tiempos" for "de todos los tiempos", two retries did not fix it). Anything further
  off is left to the check and the retry. `--no-llm` stores nothing, so it does not repair.
- **Amendment 2026-12-20 — team check.** `Check::Team`: a sentence opening "Por <team>, …" must name the team the sheet
  gives to the sheet subjects in it, and (second check, `check_teams_kb`, with the area KB) a `plays_for` team of the KB
  players in it on the event date. Only the opening form is judged (mid-sentence "por X" is ambiguous: "traspaso por
  Zubac"). Story 568 incident, `docs/notes/verification-incidents.md`. `verify_text` takes the KB `Tagger` for this.
