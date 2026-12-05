# Knowledge base (source K)

Our own verified data. Drafts may use facts from here in addition to the extracted news text.
Format, rules and usage: `docs/PLAN.md` §5. Cards are Markdown with TOML front matter (`+++`), in English.

- `relations.toml` — relation kinds and inverses.
- `common/` — cross-area entities.
- `<area>/<kind>/*.md` — one card per entity (e.g. `nba/players/<id>.md`).
- `_proposals/<area>/` — machine-generated suggestions; never applied automatically.

Every fact needs a date and a source. Keep data stable; date anything that expires.
