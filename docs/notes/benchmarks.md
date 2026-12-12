# Phase 0 model benchmark (2026-12-06)

Machine: i7-8750H, 31 GB RAM, Quadro P1000 4 GB, Ollama 0.40.21. Harness: `scripts/bench/bench.py`
(Python stdlib, dev-only). Inputs and raw results live in `data/bench/` (git-ignored).

## Articles
| id | Source | Lang | Category | Notes |
|---|---|---|---|---|
| a1 | CBS Sports — Klay Thompson passes Ray Allen | en | records | 8.3k chars; contains an **embedded 2016 tweet** ("43 PTS tonight") |
| a2 | Yahoo / USA TODAY — Curry returns to practice | en | injuries | weekday-only dates (Friday/Saturday/Monday) |
| a3 | Mundo Deportivo — Celtics 117-103 Pistons (NBA Cup) | es | games | EFE-style box score; "este sábado" = 2026-12-05 |

Common settings: `num_ctx` 8192, `think: false`, JSON Schema via `format`, explicit `num_predict` per stage.

## Speed and memory (generation tok/s, prompt tok/s)
| Model | gen tok/s | prompt tok/s | Memory | Notes |
|---|---|---|---|---|
| qwen3.5:4b | 9–10.5 | 180–235 | 3.4 GB (2.0 VRAM) | |
| gemma4:e4b | 10.6–16 | 220–315 | `ps` broken (see ollama.md) | load 11.5 s |
| qwen3.5:9b | 3.6–6 | 100–130 | 6.4 GB (1.5–1.8 VRAM) | |
| gemma4:12b | 3.2–5.1 | ~60 | 3.6 GB VRAM (nvidia-smi), RSS ~8.4 GB | slow prompt processing |
| qwen3:14b | 1.7–2.3 | ~57 | 10.9 GB (2.1 VRAM, 79% CPU) | fact sheet does not finish in 30 min |

## Editor (category + relevance + writers; temperature 0, ≤300 tokens)
qwen3.5:4b, gemma4:e4b, qwen3.5:9b: **3/3 valid JSON, correct category, allowed writers** each. 7–30 s/article.
The editor task is easy; pick on speed.

## Facts (fact sheet; temperature 0.1, ≤3500 tokens)
Schema: ≤20 facts {id, kind, text (es), evidence ≤200 chars, attribution}, ≤6 quotes, `event_date`.
"ev" = evidence found literally in the source (normalised); "own-ev" = numbers in a fact's text that are not
in that fact's own evidence.

| Model | a1 (en) | a2 (en) | a3 (es) | Time/article |
|---|---|---|---|---|
| qwen3.5:4b | ev 19/20; **5 invented numbers** (2022, 2024, 40.4…) | ev 16/17; wrong weekday date | ev 14/18; rumour w/o attribution | ~3.3 min |
| qwen3.5:9b | ev 20/20 but **fact text in English** | ev 18/19; rumour w/o attribution | ev 20/20 | 6.5–8.5 min |
| gemma4:12b | ev 17/20; 0 invented; 43-pt tweet attributed to Thursday | ev 13/15; 0 invented | ev 16/18; 0 invented; **correct event_date** | 6–7.5 min |
| qwen3:14b | did not finish in 30 min (~1.7 tok/s) | — | — | >30 min |

`event_date`: on a3 every model except gemma4:12b gave the publication date (12-06) instead of the game
(Saturday 12-05). On a2 all gave 12-07 (the next game), which is defensible — the field is ambiguous.

## Writers (sheets from gemma4:12b; real assembled prompt from `cargo run -- write --show-prompt`)
| Model | Words (a1/a2/a3) | Own errors found by reading the drafts | Time/draft |
|---|---|---|---|
| qwen3.5:9b | 670 / 443 / 449 (in range) | **teams swapped** (Joe "Boston", Walsh "Pistons"), "38-23 last quarter" (it was the 3rd), invented filler on free throws, meta-comment "ese dato no se menciona en el contexto" | 3–4.7 min |
| gemma4:12b | 451 / 327 / 315 (**short**) | none found; omits some facts (Tatum's 27 pts, Pritchard) | 2.7–4 min |
| qwen3:14b | 438 / 326 / 261 (short) | **altered quote** ("Klay es un sistema por sí mismo"), "38-23 last quarter", anglicism "shooters" | 4–5 min |

All three inherited the sheet's errors (43-pt tweet, publication date as game date, "only two players have
more 3s" without "this season", English thousands separator "4,291").

## Verifier
Synthetic test (6 genuine fact texts + 2 hand-written fabrications per article):
qwen3.5:4b, gemma4:e4b, qwen3.5:9b all **6/6 caught, 0 false alarms, 0 bad ids** — too easy to discriminate.
Real-draft test (`verifier_real`: the writer errors above): see below.

### Real drafts, LLM splits claims (`verifier_real`, PLAN §6 "Verification B" as designed)
6 known errors in 4 writer drafts (2 team swaps, "38-23 in the last quarter" ×2, invented free-throw filler,
altered Spoelstra quote). **All three models caught 0/6.** The model returned 14–19 claims for ~31 sentences:
it silently skips the awkward sentences, which are exactly the invented ones.

### Real drafts, code splits sentences (`verifier_sent`)
The draft is split into numbered sentences deterministically; the model must return one verdict
(`supported` / `unsupported` / `contradicted` + fact ids) per sentence. Coverage became 100% for every model.

| Model | Errors caught (of 6) | Sentences flagged (of 88) | Time/draft |
|---|---|---|---|
| qwen3.5:4b | **3** (38-23 last quarter ×2, filler) | 30 | 83–137 s |
| gemma4:e4b | 2 (Walsh team swap, filler) | 11 | 52–110 s |
| qwen3.5:9b | 1 (filler) | 6 | 140–186 s |

- Most qwen3.5:4b flags are genuine unsupported editorialising ("demostró una eficiencia técnica
  impresionante"), which the zero-invention rule forbids anyway. ~4 are false alarms (a sentence that is in a
  fact but adds a small detail, e.g. "en el banquillo de Detroit").
- gemma4:e4b raised 2 false "contradicted" (correct score sentence, Ausar Thompson triple-double).
- **No model caught the altered quote** → quotes must be checked deterministically against the sheet
  (Verification A), never left to the LLM.
- Cloud models in the same harness (`verifier_sent`, 2026-12-12) were **worse**, not better:
  `@cf/openai/gpt-oss-120b` 0/6 with 1/88 sentences flagged and `@cf/meta/llama-3.3-70b-instruct-fp8-fast`
  0/6 with an empty `items` list. See `docs/notes/cloud.md`.
- Team swaps remain mostly uncatchable while facts have no structured team field (finding 6).


## Findings that change the design (see ADR 005 and PLAN §6)
1. **Every number in a fact's text must appear in that fact's own evidence.** Catches invented numbers attached
   to a real evidence span (qwen3.5:4b a1). Numbers absent from the whole source → drop the fact; numbers in
   the source but not in the own evidence (≈1/article, from merging two sentences) → flag for the verifier.
2. Evidence matching: NFKC + lowercase + unify quotes/dashes + collapse spaces + strip wrapping quotes,
   ellipses and edge punctuation. Evidence joined with "..." should be split and each part checked.
3. Compact sheet: ≤20 facts, ≤6 quotes, evidence ≤200 chars, quotes only in `quotes`. Without caps the
   output hit 3500 tokens (truncated JSON) and qwen3.5:4b ran away for >10 min.
4. **`num_predict` cap is mandatory**, and the HTTP timeout must exceed the worst case.
5. Dates in fact text trip the number check and are often wrong → dates go in structured fields, resolved
   deterministically (weekday + publication date + source timezone), not written by the model.
6. **Facts need structured subject/team** (who, which team, scope like "this season"). With bare text, writers
   guess teams and drop qualifiers.
7. Strip embedded social posts (tweets, Instagram) during extraction; they carry old numbers.
8. Semantic errors with valid evidence (wrong subject, wrong team, wrong quarter) are only catchable by the
   verifier → the verifier must check claim ↔ fact meaning, not just presence of numbers.
9. **The verifier must not split claims itself.** Code splits the draft into sentences and the model returns
   one verdict per numbered sentence; a missing item counts as flagged. Recall beats precision here: a false
   alarm costs one retry, a miss publishes an invention.
10. Quotes in the draft are checked deterministically (normalised match against `original_text` /
    `translation`); the LLM accepted an altered quote in every configuration.

## Round 2: MoE models (2026-12-06)
Dense models >9B are too slow on 4 GB VRAM; MoE models with ~3–4B active parameters fit in RAM and run on CPU.
Ollama's registry blob storage (Cloudflare R2) timed out from this network, so models came from Hugging Face:
`ollama pull hf.co/unsloth/gemma-4-26B-A4B-it-GGUF:UD-Q4_K_M` (16.9 GB), copied to `gemma4-26b-a4b:q4km`.

**gemma4 26B-A4B (Q4_K_M)** — Ollama put 0/31 layers on the GPU (CPU only), ~5.5 tok/s gen, 57–134 tok/s prompt.
| Stage | a1 (en) | a2 (en) | a3 (es) | Time |
|---|---|---|---|---|
| facts | ev 11/15 (misses = "..." joins and an inserted "[this year]"); 0 invented; keeps "this season" for Dončić/Bane; ignores the 2016 tweet | ev 10/11, quotes 6/6 | ev 19/20, **correct event_date**, 3rd-quarter run right | 4–6 min |
| writer (gemma4:12b sheets) | 377 words (short); only inherited sheet errors | 353 words; "Kerr informed on 7 Dec" (ambiguous `event_date`) | 297 words (short); **teams right**, 38-23 kept in context | ~2 min |

- Fact `id`s came back empty → ids must be assigned by code, not the model.
- Same faithfulness as gemma4:12b with fewer omissions of qualifiers, and faster in both stages.
