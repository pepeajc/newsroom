# 004 — Agent instructions shared by Claude Code and opencode

- **Date:** 2026-12-05
- **Status:** accepted

## Context
The project is developed with both Claude Code and opencode. Claude Code reads `CLAUDE.md` and
`.claude/commands/`; opencode reads `AGENTS.md` (falls back to `CLAUDE.md`) and `.opencode/commands/`.

## Decision
`AGENTS.md` is the single source of agent instructions. `CLAUDE.md` contains only `@AGENTS.md`.
Commands live in `.claude/commands/`; `.opencode/commands/` holds relative symlinks to them.
Command files use only the common subset (`description` front matter, plain Markdown, `$ARGUMENTS`).

## Alternatives considered
- Two copied files — drift is guaranteed.
- Only `CLAUDE.md` (opencode fallback) — works, but the fallback is less explicit and depends on no `AGENTS.md`.

## Consequences
Edit `AGENTS.md`, never `CLAUDE.md`. A new command needs its symlink. Each tool's private memory is not
shared, so anything project-relevant must be written in the repo (docs/STATUS.md, ADRs, notes).
