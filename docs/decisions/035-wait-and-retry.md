# 035 — Scheduled commands wait for the network and Ollama, and are retried

- **Date:** 2026-12-30
- **Status:** accepted

## Context
The machine is usually off at 06:30, so `Persistent=true` fires the timers the second it boots or resumes. On
2026-12-30 `run` started at 09:46:16 without DNS, ended a second later, and Ollama came up at 09:46:21; the next try was
the 15:00 timer. The mornings of 28 and 29 December were lost the same way, and on the 26th four ready previews were
not sent. `After=network-online.target` does not help: user units cannot order themselves after system targets.

## Decision
- `run` waits up to 5 min for the host of any active source to accept a connection, then up to 5 min for Ollama;
  `deliver` waits up to 5 min for the email API host (`pipeline::wait_until`, a probe every 5 s).
- A fetch in which **every** source failed is a failed stage (it was "ok"), and a run without Ollama exits with an error
  (it only said "skipped").
- Both services: `Restart=on-failure`, `RestartSec=10min`, at most 4 starts in 3 h. Stages resume pending work and digests
  are idempotent per draft, so a retry repeats nothing.

## Alternatives considered
- `nm-online` in `ExecStartPre` — ties the units to NetworkManager and does not cover Ollama.
- Waiting without retries — an outage longer than the wait would lose the morning again.

## Consequences
- A stage that always fails is retried up to three times; each retry only does the missing work.
- The weekly KB push (`newsroom-kb-backup.service`) is not covered; a failed push goes out with the next one.
