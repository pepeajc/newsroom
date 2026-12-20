---
description: Handle an error found in a published/queued draft: find the failing layer, fix it, add a regression case, log it
---
The user found an error in a draft: $ARGUMENTS

Follow `docs/notes/verification-incidents.md` ("Procedure"): locate the draft and its fact sheet, classify which layer
failed (facts / writer / verification A / verification B), prefer a deterministic fix, add a trap case to
`tests/eval/nba/verifier.toml` and a unit test, log the incident in that note, update `docs/STATUS.md`, run
`scripts/check.sh`, and propose a commit. Tell the user if the live draft still needs rejecting in the dashboard.
