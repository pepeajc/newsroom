# 005 — Models per role and fact-sheet/verifier rules from the Phase 0 benchmark

- **Date:** 2026-12-06
- **Status:** accepted

## Context
Phase 0 benchmark (`docs/notes/benchmarks.md`) on a 4 GB P1000 + 31 GB RAM, 3 real NBA articles (2 EN, 1 ES),
candidates qwen3.5:4b, gemma4:e4b, qwen3.5:9b, gemma4:12b, qwen3:14b. Besides picking models, it exposed
failure modes that the PLAN §6 design did not prevent (team swaps, skipped claims, altered quotes).

## Decision
**Models**
| Role | Model | Why |
|---|---|---|
| editor | qwen3.5:4b | 3/3 correct like the others; shares the model with the verifier (no reload) |
| facts | gemma4-26b-a4b:q4km (Gemma 4 26B-A4B MoE, Q4_K_M) | round 2: 0 invented numbers, keeps qualifiers ("this season"), correct `event_date`, 4–6 min on CPU only |
| writers (all 4) | gemma4-26b-a4b:q4km | no own errors found, teams right, ~2 min/draft; drafts run short (fixed by prompt/word ranges in Phase 6) |
| verifier | qwen3.5:4b | best recall (3/6 real errors vs 2 and 1) at ~1.5 min/draft |

qwen3:14b is dropped: ~2 tok/s (79% on CPU), fact sheet did not finish in 30 min. Round 1 winner gemma4:12b was
replaced in round 2 by the MoE gemma4 26B-A4B: equal or better faithfulness and faster (~3–4B active params run
well on CPU). It is pulled from Hugging Face (see `docs/notes/ollama.md`).

**Fact sheet** (amends PLAN §6)
- Every fact gets structured `subject`, `team` and `scope` (e.g. "this season", "career", "game").
- Dates are structured fields resolved in code (weekday + publication date + source timezone), not model text.
- Every number in a fact's text must appear in its own evidence; absent from the source ⇒ drop the fact;
  present in the source but not the own evidence ⇒ flag for the verifier.
- Caps: ≤20 facts, ≤6 quotes, evidence ≤200 chars, explicit `num_predict`; HTTP timeout > worst case.
- Extraction strips embedded social posts (tweets/Instagram).
- Fact and quote ids are assigned by code (the MoE model returned empty ids).

**Verifier** (amends PLAN §6 "Verification B")
- Code splits the draft into numbered sentences; the model returns one verdict per sentence
  (`supported` / `unsupported` / `contradicted` + fact ids). Missing items count as flagged.
- Quotes are verified deterministically only (Verification A).

## Alternatives considered
- gemma4:e4b as verifier — faster and fewer false alarms, but lower recall; a miss publishes an invention.
- gemma4:12b (round 1 pick) — slower and loses qualifiers.
- qwen3.6:35b-a3b — not tested (disk); candidate if quality ever falls short.
- qwen3.5:9b for facts — fact text in English on an English source; for writers — swapped teams, filler.
- LLM-split claims (original design) — 0/6 real errors caught by every model.
- Ensemble verifier (qwen3.5:4b ∪ gemma4:e4b) — would catch 4/6; revisit in Phase 8 if needed.

## Consequences
- Throughput: fact sheet 4–6 min + draft ~2 min + verification ~1.5 min ≈ 8–10 min per draft, matching the
  PLAN estimate. The GPU is almost idle with the MoE model: partial offload may speed it up later.
- More `needs_review`/retries from verifier false alarms on editorial filler; acceptable by design.
- Team swaps stay hard to catch until facts carry `team` (Phase 6 schema).
