# 001 — Strict grounding via a verified fact sheet

- **Date:** 2026-12-05
- **Status:** accepted

## Context
Local 7–14B models invent facts. Drafts must contain only what the extracted news (S) or our own KB (K) says.

## Decision
Three stages per story: (1) a facts agent extracts a JSON fact sheet where every fact carries a literal
`evidence` span, checked by normalised substring match against S/K (unverifiable facts are dropped);
(2) writers see only the fact sheet, never the raw text, plus a mandatory faithfulness block;
(3) a verifier runs deterministic checks (numbers, dates, scores, quotes, proper nouns, rumour attribution)
and an LLM claim↔fact check; one retry, then `needs_review`.

## Alternatives considered
- Writer reads the raw article + "don't invent" prompt — weak, unverifiable.
- Only post-hoc LLM verification — expensive per writer and still fuzzy.

## Consequences
Full text is processed once per story (cheaper on CPU); translation handled in the fact sheet
(evidence in source language). Extra LLM call per story. Drafts may be shorter when facts are scarce.
