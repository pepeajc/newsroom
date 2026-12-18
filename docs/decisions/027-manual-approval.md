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
- Known gaps found on 2026-12-18 (closed the same day, see the amendment below):
  - Approving overwrites `drafts.report` with "Manually approved from dashboard", so the original A/B report
    (why it was `needs_review`) is lost from the DB; the `.report.md` file next to the draft still has it.
  - Saving an edited body does not change the verification state or re-run verification: an edited `verified`
    draft stays `verified` and is published unverified; `words` in the front matter is not recomputed.
  - The endpoints act on the first active area only (`first_active_area`, falls back to a hard-coded area id).

## Amendment (2026-12-18): gaps closed
- **Report kept:** approval only changes the status (`Db::set_verification`); `attempts` and the JSON report in
  `drafts.report` stay. The front matter gets `verification: approved_manual` (also in the `ready/` copy) and
  `<draft>.report.md` gets a `## Manual approval` section with the previous status.
- **Edits:** only `needs_review` drafts can be saved (the dashboard only offers Edit there). The text from the editor
  (`# title` + body) goes through `writer::patch_draft`, so `title` and `words` are recomputed (the old code also
  wrote the closing `---` on the last front-matter line). The draft stays `needs_review`; Verification A (deterministic,
  no LLM) runs on the new text and its issues are appended to the report as `## Manual edit` and shown in the toast.
  B is not re-run (it needs the LLM and is the source of most false alarms); the human approves after reading A.
- **Area:** the endpoints take the area from the story in the DB (`Db::draft`), not from the first active area;
  `GET /api/drafts/` without an area is a 400 instead of a hard-coded fallback.
- **Final for `verify --all`:** `approved_manual` drafts are skipped; `verify --story <id>` still re-checks one on purpose.

## Amendment 2026-12-18: manual rejection
- New state **`rejected`**, set only by a human (`POST /api/drafts/<story_id>/<writer_id>/reject`) from
  `needs_review`, `verified` or `approved_manual` (it also retracts an already published draft). `.../restore`
  puts a rejected draft back in `needs_review`.
- `publish` ignores `rejected` drafts (not copied, not listed in `INDEX.md`) and removes any stale copy in
  `ready/`; `verify --all` skips them like `approved_manual`.
- The dashboard shows a "Rejected" tab and an "Edition <day>" strip (will be published / waiting for you /
  verifying / rejected) for the newest output day, the base of the daily digest.
