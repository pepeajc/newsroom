# Verifier follow-ups: KB names, table headers, length gate (2026-12-14)

Three fixes for the false alarms of the live run of 2026-12-14 (`docs/STATUS.md` § Next step). The headline fix
(Verification B never saw the sheet's `factual_headline`) is in `verifier-headlines.md`; this note covers the rest.

## What the run showed

| Draft | Symptom | Cause |
|---|---|---|
| 309 Wembanyama (`recap`) | A flagged `Wemby` — "capitalised word not present in the fact sheet or glossary" | The check ignored the area KB, where `Wemby` is an alias of `victor-wembanyama` |
| 308 Podziemski (`analyst`) | B flagged `Jugador · Puntos (Denver) · …` as an unsupported sentence | `split_sentences` turned a Markdown table header into a sentence; a header row asserts nothing |
| 301 Wagner (`recap`) | `verified` at 128 words, below the recap range (150–500) | `word_range` was printed (`BELOW range`) but never enforced |
| `clean_recap` (battery) | B flagged the sentence that gives the event date | A sentence supported only by the event date had no id to name, and `supported` without an id is flagged (same defect as the title) |

## Changes

- **KB names in Verification A** (`src/verifier.rs::kb_vocabulary`): card names, aliases and nicknames of the area KB,
  folded, are allowed vocabulary for the proper-noun check. A missing KB is not fatal (the KB data is local, ADR 011): it
  narrows the vocabulary to the sheet and prints a warning. ADR 017 amendment.
- **Table header rows** (`src/verifier_b.rs::split_sentences`): a `| … |` line immediately above a `| :--- |` separator
  is dropped from the sentence list; Verification A still reads the whole body, so numbers and names in the header stay
  checked. A `|` line with no separator below it is still a sentence. ADR 018 amendment.
- **Length gate** (`src/verifier.rs::run`): a draft outside its writer's `word_range` cannot be `verified`; the report
  gets a `## Length` section and `verify` prints the count. No retry: faithfulness rule 6 forbids padding a short draft,
  so the human decides. ADR 017 amendment.
- **Event date id** (`d1`, `src/verifier_b.rs`): the date travels as `DATE d1: …` and counts as a known id only when the
  sheet has one, like `t1` for the title. ADR 018 amendment.

## Measurements

- `verify --area nba --all --no-llm` (A only, 14 drafts, 2026-12-14): **0 deterministic issues**. Before the change,
  story 309 had the `Wemby` issue.
- Length gate: unit test `length_gate_uses_the_writer_range` (bounds inclusive). Story 301 (128 words, recap 150–500) is
  the live example: with the gate it is `needs_review` instead of `verified`.
- Trap battery (`tests/eval/nba/verifier.toml`, 9 traps + 2 clean at the time, `qwen3.5:4b`; now 10 traps, see verification-incidents.md): **9/9 traps caught, 0/2 false alarms**
  after the changes (the run before the event-date id gave 9/9 and 1/2, the false alarm being `clean_recap`).
- Headline battery (`verifier_headlines.toml`): see `verifier-headlines.md`.

## Follow-up (2026-12-15)

- The three drafts of 2026-12-14 (`298`, `308`, `309`) were re-verified `verified` (see `STATUS.md`).
- Story 301 stayed `needs_review` only by the length gate; its 8 S facts were fully covered by 128 words. The NBA
  `recap`/`market` minimums were calibrated (`150 → 120`, `200 → 140`, ADR 024), and `verify --story <ID>` allows
  re-checking one draft without re-verifying the whole area. 301 re-verified `verified` (2026-12-15, 0/7 flagged).
- Story 309's draft title was the English headline in a Spanish body. The verifier accepts a translation *or* the
  original (it is not a language checker); the writer-side answer is faithfulness rule 8.
