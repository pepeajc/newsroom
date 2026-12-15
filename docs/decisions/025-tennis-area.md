# 025 — Second area: tennis (ATP/WTA), prepared inactive

- **Date:** 2026-12-15
- **Status:** accepted

## Context
Phase 9 asks for a second area built from `config/areas/_template/` to prove the code and config are area-agnostic
(ADR 002) and to refine the template/guide. The user chose tennis (ATP/WTA) on 2026-12-15.

## Decision
- Add `config/areas/tennis/` with `id = "tennis"`, `active = false` and `output_language = "es"`.
- Categories: `results`, `rankings`, `injuries`, `tournaments`, `analysis`, `off_court`, `business`, `discard`.
- Three writers: `recap` (match reports, 120–500 words), `analyst` (stats/rankings, 250–700), `explainer`
  (general news, 200–450), with tennis persona/skill and shared common skills.
- Four RSS source candidates (Mundo Deportivo, Marca, ESPN, BBC) are configured with `active = false`. ATP/WTA
  official feeds were rejected for now (403/404 on 2026-12-15). See `docs/notes/sources-tennis.md`.
- Local KB folders `kb/tennis/{players,tournaments}` and `kb/_proposals/tennis/` are created (git-ignored, ADR 011);
  no cards are imported yet.
- The area stays inactive until each source passes robots/terms review and a body-extraction dry run, then
  `run --area tennis --dry-run` passes before the first live run.

## Alternatives considered
- Activate the area immediately with guessed source selectors — risks scraping without a terms review and noisy
  drafts; keeping `active = false` prevents the daily timer from picking it up.
- Reuse the NBA categories/writers unchanged — the editor relies on category descriptions and tennis needs its own
  match-recap skill and vocabulary.
- Copy NBA word ranges (`recap` 150, `market` 200) — ADR 024 showed lean sheets need lower floors; tennis starts at
  the calibrated ranges (recap 120, analyst 250, explainer 200).

## Consequences
- `config check` now validates two areas (tennis shown as `[inactive]`, 0/4 sources active).
- `kb validate --area tennis`, `write --area tennis --writer recap --show-prompt` and `run --area tennis --dry-run`
  work with empty data; the daily timer ignores tennis until `active = true`.
- Next work: source review and activation, then an initial KB import for tennis players/tournaments.
