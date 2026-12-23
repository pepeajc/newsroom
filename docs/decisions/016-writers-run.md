# 016 — `write`: routed writers, compact sheet view, drafts with front matter

- **Date:** 2026-12-09
- **Status:** accepted

## Decision
- `write --area <id> [--writer <id>] [--limit N]` (`writer::run`): every story with a fact sheet and an article in
  state `has_facts`/`written` gets the writers the editor routed (`evaluations.writers`) that have no row in
  `drafts` yet. Jobs are sorted by writer model so Ollama does not reload weights. A failure fills
  `articles.error` and is retried next run.
- The writer sees `writer::writer_view(sheet)`, not the stored JSON: no `evidence`, `source_url` or checker
  flags (they cost context and invite copying source wording). K facts keep their `date`.
- Plain-text generation (`Ollama::chat_text`, same options as `chat_json` without `format`). The user turn asks
  for `# Headline` on the first line; if missing, the sheet's `factual_headline` is the title.
- Output `output/<area>/<local date>/<story_id>-<slug>--<writer>.md` with YAML front matter: title, area,
  language, writer, model, `status: draft`, `verification: pending`, generated, event_date, words, sources
  (name + url). `drafts` row (verification `pending`), article state `written`.
- Word count is checked against `word_range` and only reported (`BELOW`/`ABOVE range`). No retry or padding:
  faithfulness rule 6 prefers a short text to an invented one. First live run (4 drafts, 8–9 facts per sheet): 167–333 words, all below the old ranges, so the NBA ranges were
  lowered (recap 150–500, analyst 250–700, market 200–500, explainer 200–450). Revisit with more sheets.

## Consequences
- The verifier (Phase 7) reads `drafts` + `fact_sheets` and updates `verification`.
- Re-writing a draft means deleting its `drafts` row.

## Amendment: one retry for a short draft with a rich sheet (2026-12-23)
- Of 71 drafts with a sheet, 9 were below their writer's minimum: 3 with 5–7 facts (a thin sheet: faithfulness rule
  6 forbids padding, a human decides) and 6 with 12–19 facts (the writer used only part of the sheet; every draft
  in range had at least 6–8 facts, median 14–26).
- `write` now asks the writer **once more** when the draft is below `word_range` and the sheet has **≥ 10 facts**:
  the short draft goes back with its word count, the range, the number of facts and the instruction to use more
  of the sheet's facts as stated, without adding, repeating or padding ("a shorter article is correct").
- The retry replaces the first draft only if it is longer and not above the range; else the first is kept and the
  `verify` length gate sends it to `needs_review` as before. The retry is logged (`[short] …`); its time is added
  to the draft's duration. Verification A + B judge the result like any draft.
