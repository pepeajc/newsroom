# 002 — Multi-area by configuration

- **Date:** 2026-12-05
- **Status:** accepted

## Context
Start with the NBA, then add other topic areas with their own specialised writers.

## Decision
An area = `config/areas/<id>/` (area.toml, sources.toml, glossary.toml, writers/) + `kb/<id>/`.
Shared skills in `config/skills/` referenced as `@common/<file>`. Folders starting with `_` are ignored
(`_template` is the starting point). The code never hard-codes an area. The DB carries an `area` column.

## Alternatives considered
- One config per deployment / separate binaries — duplicated effort, no shared KB (`kb/common/`).

## Consequences
New areas need no code changes. Validation must be generic (routing ↔ categories ↔ writers ↔ files).
