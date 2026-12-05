# newsroom

A local multi-agent newsroom written in Rust, running on [Ollama](https://ollama.com).

Every day it fetches news (RSS/HTML), removes duplicates, lets an **editor** agent score and route each
story, builds a verified **fact sheet**, has specialised **writer** agents draft articles, and runs a
**verifier** that checks every claim before a draft is accepted.

The core rule is **zero invention**: drafts may only use the extracted source text and our own knowledge
base cards (`kb/`). The model's prior knowledge is used for language and style, never for facts.
Output is always a draft for human review.

Topics are organised as **areas** defined purely by configuration (`config/areas/<id>/` + `kb/<id>/`).
The first area is the NBA, with drafts written in Spanish.

> **Status:** early development. Phase 1 (skeleton, config loader, prompt assembler) is done.
> See [`docs/STATUS.md`](docs/STATUS.md) for the current phase and [`docs/PLAN.md`](docs/PLAN.md) for the full design.

## Quick start

Requires Rust (edition 2024). Ollama is needed from the pipeline phases onwards.

```bash
cargo test
cargo run -- config check                                   # validate config/ and print a summary
cargo run -- write --area nba --writer recap --show-prompt  # inspect an assembled writer prompt
```

## Layout

| Path | Contents |
|---|---|
| `src/` | Rust code (area-agnostic) |
| `config/` | `global.toml`, shared skills, per-area config and writers |
| `kb/` | knowledge base cards and relations |
| `system_prompts/` | shared prompts such as the faithfulness rules |
| `docs/` | plan, status, ADRs (`decisions/`) and notes |

## License

[MIT](LICENSE)
