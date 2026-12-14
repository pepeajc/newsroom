# Phase 6 — Facts and Writers: step-by-step plan

> **Status: CLOSED** (steps 1–5 done, 2026-12-12; ADRs 014–016). The "done so far" line at the bottom is
> historical; see `docs/STATUS.md` for the current state.

Goal: from an approved story, a verified fact sheet, then Spanish drafts from it (PLAN §1 steps 5–8, §6).
Core rule: the writer sees only the fact sheet (S = article text, K = KB cards).

1. **Facts agent** (ADR 014): `facts --area <id> [--limit N]` downloads the body of approved articles, tags KB
   entities, asks the facts model for a JSON Schema fact sheet and checks it in code (literal evidence, numbers,
   attribution, quotes, plausible `event_date`). Stored in `fact_sheets`; article state `has_facts`.
2. **K-fact injection** within a token budget: cards of the entities found in step 6 (current team, coach,
   relations on the event date) become `origin: "K"` facts with their card `[source: …]` as evidence, dated.
3. **Writers**: `write --area <id>` assembles the prompt (`writer::assemble_prompt`) with the fact sheet, runs the
   writers chosen by the editor, model-grouped to avoid reloads; the `.md` output carries front matter with
   sources, writer, model and verification status `pending`. Fix drafts running short of `word_range` (ADR 005).
4. **Skills** for the NBA writers (game recap, stats table, attribution, absolute dates) refined on real sheets.
5. Tests, clippy, PLAN §6 / STATUS / AGENTS module map, commit.

Done so far: step 1, step 2, step 3 (ADRs 014–016); first live run 2026-12-10: 3 sheets, 4 drafts.
