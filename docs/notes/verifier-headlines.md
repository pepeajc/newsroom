# Verifier strictness on headlines (2026-12-14)

Fix for the first item of `docs/STATUS.md` § Next step: Verification B flagged faithful titles because it only saw
the fact sheet's facts, never the sheet's own `factual_headline`.

## What was measured (pre-fix, live runs of 2026-12-14)

Two runs of the same day (10:17 and 12:23) used the pre-fix binary. Journal evidence for the Wembanyama recap
(story 309):

```
#1 Unsupported: Wembanyama's Huge Game, Gillespie's Breakout Fuel Spurs' OT Comeback Win Over Clippers
   — Title is not in the fact sheet; unsupported.
```

The sheet of story 309 has exactly that string as `factual_headline` (checked in `fact_sheets`), so the title was
faithful to the sheet: B flagged it only because the headline was not part of its prompt. Cost: one flag in the
correction message and a rewrite round (the draft ended `needs_review` anyway, for a different sentence).

## Change

- `system_prompts/faithfulness_rules.md` rule 8: the headline says what `factual_headline` says, translated, with no
  added causes, consequences, context or qualifiers. Rule 9: dates only for what the sheet dates.
- `system_prompts/verifier.md`: the draft's first line is its TITLE; the sheet headline is the fact `t1`, and a
  supported title names `t1` plus the facts it restates.
- `src/verifier_b.rs`: `user_prompt` sends `TITLE t1: …` (`TITLE: (none)` when the sheet has no headline) and
  `DATE d1: …` (`DATE: (unknown)` when there is no event date), and `build_results` accepts `t1`/`d1` as known ids
  only when they exist — every `supported` verdict needs an id, so a sentence supported only by the headline or the
  date would otherwise be flagged again (the date hole showed up live on story 298, see below).
- Writer skills (`rigorous_tone`, `seo_blog_structure`) and the explainer profile point at rule 8.

## Measurements (local `qwen3.5:4b`)

Headline battery (`tests/eval/nba/verifier_headlines.toml`, 1 clean + 1 trap):

| Binary | False alarms | `invented_title_qualifier` caught |
|---|---|---|
| pre-fix | **1/1** (`'Gran partido' and 'impulsa la remontada' are not in the facts`) | 1/1 |
| with the fix | **0/1** | 1/1 |

The clean case reproduces the live false positive (title words from the headline, absent from the facts); the trap is
the same body plus "en un duelo decisivo", which no fact states, so the relaxed rule is not a blanket pass.

Main battery (`tests/eval/nba/verifier.toml`, 9 traps + 2 clean): **9/9 traps caught, 0/2 false alarms** with the fix
(pre-fix baseline in `docs/notes/cloud.md`: 8/8 traps + 0/2 on the 10-case battery).

Live evidence for the date hole, from the `needs_review` report of story 298 (run of 2026-12-14 10:17):

```
#2 Supported FLAGGED Los New Orleans Pelicans vencieron a los Sacramento Kings 122-110 el 13 de diciembre de 2026,
   rompiendo una racha de tres derrotas. — Date matches fact sheet header. []
```

B said `supported` but had no id to name for the event date, so code flagged it (ADR 018). With `d1` the same battery
case passes; without it the battery gave 9/9 + 1/2 (the false alarm being `clean_recap`).

## The regression the battery caught

The first version of the change sent `TITLE: …` without an id. `clean_recap` then FAILed: the model answered
`#1 Supported: … — Title matches fact f1 exactly` with an empty `fact_ids`, and the merge step flags any `supported`
verdict that names no id (ADR 018). The id `t1` fixes it without relaxing that rule, and the unit test
`the_headline_id_supports_a_title_only_when_it_exists` pins both sides: `t1` counts only when a headline exists.

## Known hole (not fixed here)

A draft whose title stays in the source language now passes: `t1` is the English headline and the verifier accepts a
translation *or* the original. Story 309 is the example — its draft title was the English headline in a Spanish body.
The verifier is not a language checker; the writer-side answer is faithfulness rule 8 (translate the headline) plus,
if it keeps happening, a cheap code check that the title matches `output_language`.

## Not in scope (done in `verifier-followups.md`)

Story 308 (analyst) shows the other flavour of over-strictness: a table header line and a summary sentence were flagged
("Sentence is a label/header, not a claim"), 404 s and `needs_review`. Sentence splitting skips Markdown table headers
since the follow-up (ADR 018 amendment, 2026-12-14).

## How to run

```
cargo run -- verify --area nba --labelled tests/eval/nba/verifier_headlines.toml   # headline cases (~4 min, local)
cargo run -- verify --area nba --labelled tests/eval/nba/verifier.toml            # full battery (~20 min, local)
```
