# Knowledge base (source K)

Our own verified data. Drafts may use facts from here in addition to the extracted news text.
Format, rules and usage: `docs/PLAN.md` §5. Cards are Markdown with TOML front matter (`+++`), in English.

- `relations.toml` — relation kinds and inverses.
- `common/` — cross-area entities.
- `<area>/<kind>/*.md` — one card per entity (e.g. `nba/players/<id>.md`).
- `_proposals/<area>/` — machine-generated suggestions; never applied automatically.

Area folders (`<area>/`, `_proposals/<area>/`) are git-ignored: the data stays local and may go to a
separate private repo (ADR 011). Only `relations.toml`, `common/` and this README are versioned.

Every fact needs a date and a source. Keep data stable; date anything that expires.
