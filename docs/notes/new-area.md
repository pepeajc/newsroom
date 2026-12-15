# How to add a new area

1. `cp -r config/areas/_template config/areas/<id>` and set `id = "<id>"` (must equal the folder name). Keep
   `active = false` (the template default) until the source review and dry run pass; otherwise the daily timer
   picks the area up before it is ready.
2. Edit `area.toml`: categories (keep `discard`) with a one-line `[classification.descriptions]` each (what belongs and what does not — the 4B editor relies on them), routing (every non-discard category → ≥1 writer),
   selection criteria, rumour policy, `output_language`. `config check` shows inactive areas as `[inactive]`.
3. Edit `sources.toml` (keep every source `active = false` until robots/terms and extraction are checked; `html`
   sources need `link_selector`). Record candidates and the activation checklist in `docs/notes/sources-<id>.md`.
4. Edit `glossary.toml` (terms + allowed vocabulary).
5. Writers: `writers/profiles.toml`, one persona per writer in `writers/prompts/`, area skills in
   `writers/skills/`; reuse shared skills with `@common/<file>.md`. Use calibrated `word_range` floors
   (ADR 024: recap 120, explainer 200) and remember the length gate runs in `verify`.
6. Create `kb/<id>/<kind>/` folders for the area's entity types and `kb/_proposals/<id>/` (both git-ignored, ADR 011).
7. `cargo run -- config check`, `cargo run -- kb validate --area <id>`,
   `cargo run -- write --area <id> --writer <w> --show-prompt` and `cargo run -- run --area <id> --dry-run`.
   `fetch --dry-run` needs at least one active source, so test a source by flipping it on temporarily while the
   area stays inactive.
8. Record an ADR in `docs/decisions/`. When the sources pass review, flip them and the area to `active = true`.
