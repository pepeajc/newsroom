---
description: End-of-session wrap-up — update STATUS, ADRs and notes, then propose a commit
---
Wrap up this work session for the newsroom project. Everything you write in the repo is in English;
talk to the user in Spanish.

1. Review what changed this session (`git status`, `git diff --stat`, and the conversation).
2. Update `docs/STATUS.md`: date, current phase, Done (append concisely), the **next concrete step**, blockers.
   Tick completed items in `docs/PLAN.md` §10.
3. For each non-trivial decision taken this session, add an ADR in `docs/decisions/` (copy `000-template.md`,
   next number, ≤ 20 lines). If a decision changes the design, update the relevant § of `docs/PLAN.md`.
4. For anything that took effort to discover and is not obvious from the code, add or update a note in
   `docs/notes/`.
5. If commands, module map or layout changed, update `AGENTS.md` (keep it ≤ 80 lines; `CLAUDE.md` only imports it).
6. Run `cargo test` and `cargo clippy --all-targets`; report failures instead of hiding them.
7. Show the user a summary and a proposed commit message; commit only after they confirm.
