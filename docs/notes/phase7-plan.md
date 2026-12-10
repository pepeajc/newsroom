# Phase 7 — Verifier: step-by-step plan

Goal: no draft leaves as `verified` unless every claim is backed by its fact sheet (PLAN §6, ADR 005, ADR 017).

1. **Verification A** (done, ADR 017): `src/verifier.rs`, `verify --area <id> [--all]`. Numbers, quoted text, proper
   nouns, rumour attribution — deterministic, against what the writer saw (sheet view + glossary). Prints issues, stores nothing.
2. **Verification B**: sentence-level LLM verdicts (`supported`/`unsupported`/`contradicted` + fact ids) with
   `models.verifier` (qwen3.5:4b), JSON Schema `format`; missing item = flagged.
3. **Result + correction loop**: store `verification` (`verified`/`needs_review`), `attempts`, `report` JSON in `drafts`;
   one retry of the writer with the concrete issue list (`writer_retries`); front matter updated; `max_unsupported_claims`.
4. **Trap battery**: altered stats, player on the wrong team, invented quote, unattributed rumour — drafts in
   `tests/fixtures/` that A+B must catch (A in unit tests, B as a labelled live eval like `evaluate --labelled`).
5. Tests, clippy, PLAN §6 / STATUS / AGENTS module map, commit.
