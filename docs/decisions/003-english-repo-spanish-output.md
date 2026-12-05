# 003 — English repo, Spanish output

- **Date:** 2026-12-05
- **Status:** accepted

## Context
The user prefers English for all project artifacts; the drafts target a Spanish audience.

## Decision
Code, identifiers, config keys, docs, internal prompts, KB cards and commits are in English.
Drafts are written in each area's `output_language` (NBA: `es`). Prompts name the language explicitly
("Write … in Spanish"). Console conversation with the user stays in Spanish.

## Consequences
Glossaries map source terms to the output language. KB facts in English work with mostly-English sources.
