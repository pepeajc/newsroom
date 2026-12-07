# How to add a new area

1. `cp -r config/areas/_template config/areas/<id>` and set `id = "<id>"` (must equal the folder name).
2. Edit `area.toml`: categories (keep `discard`) with a one-line `[classification.descriptions]` each (what belongs and what does not — the 4B editor relies on them), routing (every non-discard category → ≥1 writer),
   selection criteria, rumour policy, `output_language`.
3. Edit `sources.toml` (keep `active = false` until checked; `html` sources need `link_selector`).
4. Edit `glossary.toml` (terms + allowed vocabulary).
5. Writers: `writers/profiles.toml`, one persona per writer in `writers/prompts/`, area skills in
   `writers/skills/`; reuse shared skills with `@common/<file>.md`.
6. Create `kb/<id>/<kind>/` folders for the area's entity types.
7. `cargo run -- config check` and `cargo run -- write --area <id> --writer <w> --show-prompt`.
8. Record an ADR in `docs/decisions/`.
