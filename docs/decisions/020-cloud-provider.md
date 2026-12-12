# ADR 020 — Optional cloud backend (OpenAI-compatible), local stays the default

_Date: 2026-12-12 · Status: accepted_

## Context

Phase 0 chose models for a 4 GB GPU and ~42 GB/s of RAM bandwidth. That ceiling is the reason for
two things that hurt quality, not speed:

1. **The verifier is the weak link.** On real drafts, `qwen3.5:4b` caught 3 of 6 known errors and
   `gemma4:e4b` 2 of 6 (benchmarks.md, `verifier_sent`). Recall is the safety property the whole
   pipeline rests on.
2. **The fact sheet is capped** (≥20 facts, evidence ≤200 chars) because a local model truncated at
   3500 tokens. The cap is a hardware artefact, not a design goal.

Hardware is maxed out: CPU and GPU are soldered, RAM bandwidth cannot grow. The alternatives were
buying an eGPU/mini-PC (see the hardware analysis) or spending the same quality budget on a hosted
model for the few calls that matter.

## Decision

Model choice becomes **per role and per backend**, and a second backend may be configured:

```toml
[models]                                                 # the defaults below stay local
editor   = "qwen3.5:4b"                                  # bare string = local Ollama
facts    = "gemma4-26b-a4b:q4km"
verifier = "qwen3.5:4b"
# Any role may instead be remote:
# verifier = { cloud = "@cf/openai/gpt-oss-120b" }
# or one command: `verify ... --model cloud:@cf/openai/gpt-oss-120b`

[cloud]                                                   # optional; absent = fully local
base_url = "https://api.cloudflare.com/client/v4/accounts/{account_id}/ai/v1"
account_id_env = "CLOUDFLARE_ACCOUNT_ID"
api_key_env    = "CLOUDFLARE_API_TOKEN"
reasoning_effort = "low"
```

- `ModelSpec` is an untagged enum: a bare string is local, `{ cloud = "<id>" }` is remote.
  `--model cloud:<id>` overrides one command without editing the TOML.
- `src/cloud.rs` speaks the OpenAI-compatible `POST /chat/completions` subset (system + user
  messages, `temperature`, `max_tokens`, `response_format: json_schema`, bearer auth). Any provider
  with that shape works; Cloudflare Workers AI is the configured one.
- `src/llm.rs` dispatches by spec, so callers keep one client and one request type.
- Credentials live in `<root>/env.local` (git-ignored, loaded at startup, the process environment
  wins) or in the service's `EnvironmentFile=`. **Never** in `config/`.
- `config check` rejects a cloud model when `[cloud]` is missing and rejects a malformed cloud block,
  so the failure is deterministic instead of appearing mid-run.
- `reasoning_effort` is validated (`low|medium|high`) because `none` is a 400 and an unset value lets
  reasoning models spend the whole `max_tokens` before emitting JSON.

## Measured (2026-12-12)

### Trap battery — `verify --area nba --labelled tests/eval/nba/verifier.toml`

| Verifier | Traps caught | False alarms | Wall time | Cost |
|---|---|---|---|---|
| `qwen3.5:4b` (local, default) | 8/8 | 0/2 | ~25 min | 0 |
| `@cf/openai/gpt-oss-120b` | 8/8 | 0/2 | 32 s | ~390 neurons |

Both pass: the battery is saturated, so it cannot rank verifiers.

### Real drafts — `scripts/bench/bench.py verifier_sent` (4 drafts, 6 known errors)

| Verifier | Errors caught | Sentences flagged | Unusable answers | Cost |
|---|---|---|---|---|
| `qwen3.5:4b` (local) | 3/6 | 30/88 | 0 | 0 |
| `gemma4:e4b` (local) | 2/6 | 11/88 | 0 | 0 |
| `qwen3.5:9b` (local) | 1/6 | 6/88 | 0 | 0 |
| `@cf/openai/gpt-oss-120b` | **0/6** | 1/88 | 0 | ~520 neurons |
| `@cf/meta/llama-3.3-70b-instruct-fp8-fast` | 0/6 | 0/88 | 4/4 (`{"items": []}`) | ~230 neurons |

The bigger models are **more permissive**, not better: `gpt-oss-120b` marked "Boston Celtics 117-103"
supported in a draft where the teams are swapped, and cited a fact id for the altered Spoelstra quote.
Recall here is a prompt problem, not a parameter-count problem.

## Decision, restated

The provider abstraction is accepted as **capability**, and local stays the **default**. The cloud pays
off where the ceiling is throughput or context, not where it is judgement:

- **Facts** is the natural first move: the ADR 005 caps (≥20 facts, evidence ≤200 chars) exist because the
  local model truncates at 3500 tokens, not because the sheet should be small.
- **Verifier**: only with rules that force per-sentence verdicts and treat any unproven detail as a
  problem. Switching the model alone, as measured above, loses recall.
- **Writers**: unmeasured; the local drafts are already inside the word ranges and the failures found
  were fact-handling, not style.

A ten-draft verifier battery costs ~390 neurons and the four real drafts ~520; the free Workers AI
allocation is 10 000/day, so the cost is not the constraint — the prompt is.

## Consequences

- **Data leaves the machine** when a cloud model is used: the article body, its fact sheet and the
  draft go to the provider. Public news, but it is a third party; `sources.toml` has no per-source
  opt-out yet, and that is the natural follow-up if a source's terms ever forbid it.
- **Reproducibility**: pin the model id (`gpt-oss-120b`, not a moving alias) and keep storing the
  model name in `fact_sheets`/`drafts`. Cloud sampling is not bit-reproducible even at
  `temperature = 0`, so a published draft must be audited from its stored sheet and report, not by
  regenerating it.
- **Availability**: free tiers change without notice. The local path stays default and complete;
  `verify --no-llm` and `--model <local>` must keep working.
- **Structured output is best effort**: the provider can answer `JSON Mode couldn't be met`. That is
  an error, not a silent fallback, and the retry policy treats it as a regular failure.
- Bit-for-bit cost tracking: `usage.neurons` is stored per call and logged, so the daily spend is
  visible.
