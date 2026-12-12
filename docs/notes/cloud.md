# Cloud backend (Cloudflare Workers AI) — how to use and what it costs

Companion to ADR 020. The pipeline stays local by default; a role's model can be moved to an
OpenAI-compatible provider without touching the rest of the code.

## Configure

`config/global.toml`:

```toml
[models]
editor   = "qwen3.5:4b"                              # bare string = local Ollama
facts    = "gemma4-26b-a4b:q4km"
verifier = { cloud = "@cf/openai/gpt-oss-120b" }     # table = remote

[cloud]                                              # optional; absent = fully local
base_url = "https://api.cloudflare.com/client/v4/accounts/{account_id}/ai/v1"
account_id_env = "CLOUDFLARE_ACCOUNT_ID"
api_key_env    = "CLOUDFLARE_API_TOKEN"
reasoning_effort = "low"
```

Credentials go in `<repo>/env.local`, which is git-ignored and loaded at startup (variables already in
the environment win, so `EnvironmentFile=` in systemd also works):

```
CLOUDFLARE_ACCOUNT_ID=...
CLOUDFLARE_API_TOKEN=...
```

Writer models are per area (`config/areas/<id>/writers/profiles.toml`) and accept the same
`{ cloud = "..." }` form.

`config check` fails deterministically when a model is remote and `[cloud]` is missing, when
`base_url` is not https / lacks `{account_id}`, when an env-var name is empty, or when
`reasoning_effort` is not `low|medium|high`.

## Run one command against the cloud

`--model` overrides the configured model for that invocation only:

```
cargo run -- verify --area nba --labelled tests/eval/nba/verifier.toml --model cloud:@cf/openai/gpt-oss-120b
cargo run -- facts  --area nba --limit 1 --model cloud:@cf/openai/gpt-oss-120b
```

`cloud:<id>` selects the remote backend; anything else is a local Ollama name. `verify --no-llm` keeps
working (deterministic checks only).

Each cloud call logs `model`, `neurons`, `completion_tokens` and `seconds` at INFO, so a run shows its
own bill.

## Models that answer JSON Schema on the free tier

Probe of 2026-12-12 (`POST /ai/v1/chat/completions`, `response_format: {type: "json_schema"}`, 25–76
prompt tokens, `reasoning_effort = low`):

| Model | JSON | Probe latency | Neurons (probe) | Notes |
|---|---|---|---|---|
| `@cf/meta/llama-3.3-70b-instruct-fp8-fast` | ✅ | 0.4 s | 2.4 | fastest and cheapest of the shortlist |
| `@cf/openai/gpt-oss-120b` | ✅ | 1.7 s | 7.1 | needs `reasoning_effort = low` |
| `@cf/qwen/qwen3.8-27b` | ✅ | 1.4 s | 8.9 | needs `reasoning_effort = low` |
| `@cf/google/gemma-4-26b-a4b-it` | ✅ | 3.4 s | 3.7 | 128 tokens of thinking before the answer; give it room |
| `@cf/zai-org/glm-4.7-flash` | ⚠️ | 1.4 s | 4.7 | spent the whole `max_tokens` thinking and returned `content: null` |

List the current catalogue yourself (models are deprecated without notice; the account is in `env.local`):

```
set -a && . ./env.local && set +a
curl -s "https://api.cloudflare.com/client/v4/accounts/$CLOUDFLARE_ACCOUNT_ID/ai/models/search?task=Text%20Generation&per_page=100" \
  -H "Authorization: Bearer $CLOUDFLARE_API_TOKEN" | python3 -c 'import json,sys; [print(m["name"]) for m in json.load(sys.stdin)["result"]]'
```

## Measured: verifier trap battery

`verify --area nba --labelled tests/eval/nba/verifier.toml` (8 traps, 2 clean drafts):

| Verifier | Traps caught | False alarms | Wall time | Cost |
|---|---|---|---|---|
| `qwen3.5:4b` (local, default) | 8/8 | 0/2 | ~25 min | 0 |
| `@cf/openai/gpt-oss-120b` | 8/8 | 0/2 | **32 s** | ~390 neurons |

**The battery is saturated**: each trap is one blatant invention in a short draft, so it cannot rank
verifiers — both pass. It only proves the cloud answers reliably enough to run (valid JSON, schema met,
zero false alarms).

## Measured: real drafts — the number that matters

`python3 scripts/bench/bench.py verifier_sent --models ... --sheets-from gemma4:12b` (four real writer
drafts, 6 known errors, 88 sentences):

| Verifier | Errors caught | Sentences flagged | Unusable answers | Cost |
|---|---|---|---|---|
| `qwen3.5:4b` (local) | **3/6** | 30/88 | 0 | 0 |
| `gemma4:e4b` (local) | 2/6 | 11/88 | 0 | 0 |
| `qwen3.5:9b` (local) | 1/6 | 6/88 | 0 | 0 |
| `@cf/openai/gpt-oss-120b` | 0/6 | 1/88 | 0 | ~520 neurons |
| `@cf/meta/llama-3.3-70b-instruct-fp8-fast` | 0/6 | 0/88 | 4/4 (`{"items": []}`) | ~230 neurons |

The cloud models here are **more permissive**, not better. `gpt-oss-120b` returned `supported` for
"Boston Celtics 117-103" in a draft where the teams are swapped, for "anotó 21 puntos" credited to the
wrong player, and for the altered Spoelstra quote (with a fact id cited). `llama-3.3-70b` ignored the
schema entirely and answered `{"items": []}` for all four drafts — the harness used to score an empty
list as "everything flagged", which is why `sent_metrics` now counts unanswered sentences as `missing`.

Recall is a **prompt** problem, not a parameter-count problem: the small local model flags more because
the production rules tell it to. So:

- Keep the verifier local until the prompt is tightened; switching the model alone loses recall.
- Use the cloud where the ceiling is throughput/context (facts, and the truncation-driven caps in
  ADR 005), not where it is judgement.
- Re-run `verifier_sent` before trusting any cloud verifier: it takes ~1 min and ~500 neurons.

## Cost

Workers AI bills neurons: 10 000 per day free, then $0.011 per 1 000. The ten-draft battery above
consumed ~390 neurons (≈4 % of the free day). A full daily pipeline (facts + writer + verifier for
~5 stories) is estimated at 2–3 k neurons, i.e. it fits in the free allocation with room to spare.

## Gotchas

- **`finish_reason = "length"` is an error, not a truncated draft.** `Cloud` bails instead of parsing
  half a JSON object, so raise `max_tokens` rather than tuning the parser.
- **Reasoning models eat `max_tokens` before answering.** Without `reasoning_effort`
  `gpt-oss-120b` returned no content at all at `max_tokens = 60`; `none` is a 400.
- **JSON Schema is best effort.** The provider may answer `JSON Mode couldn't be met`; that surfaces as
  a normal call error and the retry policy handles it.
- **Deprecated ids return HTTP 410** (`Model has been deprecated: ... was deprecated on 2026-11-20`).
  Pin an id you have actually called, and re-check the catalogue before a big run.
- **Not reproducible.** Cloud sampling is not bit-reproducible even at `temperature = 0`; audit a
  published draft from its stored fact sheet and report, never by regenerating it.
- **Data leaves the machine** on cloud calls: article body, fact sheet and draft go to the provider.
  Public news, but there is no per-source opt-out yet.
