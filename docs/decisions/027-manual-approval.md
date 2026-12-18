# 027 — Manual approval of drafts from the dashboard

- **Date:** 2026-12-18 (implemented 2026-12-17)
- **Status:** accepted
- **Related:** ADR 017/018 (verification A/B), ADR 019 (publish), ADR 021 (dashboard)

## Context
Every run leaves some drafts in `needs_review` (6–9 per run on 2026-12-16/17). Reviewing them meant opening the
`.md` and `.report.md` files by hand and there was no way to promote a draft the human judged correct: only
`verified` drafts reached `ready/`. Several of those `needs_review` drafts are verifier false alarms or short but
faithful texts (length gate, ADR 024), so a human override is needed.

## Decision
- New verification state **`approved_manual`**, set only by a human from the dashboard
  (`POST /api/drafts/<story_id>/<writer_id>/approve`). Allowed from `verified` and `needs_review`; anything else
  (`pending`, …) is refused with 400.
- Approving copies the draft to `output/<area>/<date>/ready/` immediately and `publish` (`output.rs`) treats
  `approved_manual` like `verified`, so later runs keep it in `ready/` and `INDEX.md`.
- `POST /api/drafts/<story_id>/<writer_id>/save` replaces the draft body on disk, keeping the front matter.
- A "Publish now" button runs the publish step without waiting for the next `run`.
- The endpoints share the dashboard's existing protection (loopback only, Host + Origin + token checks, ADR 021).

## Alternatives considered
- Reuse `verified` for manual approvals — loses the difference between machine and human checks; rejected.
- Re-run `verify --story` after every edit and approve only if it passes — the verifier is what produced the false
  alarms being overridden; kept as a possible follow-up for edits only (see Consequences).

## Consequences
- The core rule (zero invention, AGENTS.md) is now enforced by code **or** by an explicit human decision; the
  state name makes every override auditable in `drafts.verification`.
- Known gaps (2026-12-18), to fix before relying on it heavily:
  - Approving overwrites `drafts.report` with "Manually approved from dashboard", so the original A/B report
    (why it was `needs_review`) is lost from the DB; the `.report.md` file next to the draft still has it.
  - Saving an edited body does not change the verification state or re-run verification: an edited `verified`
    draft stays `verified` and is published unverified; `words` in the front matter is not recomputed.
  - The endpoints act on the first active area only (`first_active_area`, falls back to a hard-coded area id).
