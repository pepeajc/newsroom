# First live `run` (2026-12-12) — what it showed

Command: `target/release/newsroom run --area nba` (local models: qwen3.5:4b editor/verifier, gemma4 26B-A4B facts/writers).

- Flow: fetch ok → editor 59 stories (75 kept by the prefilter of 230 articles) → 5 approved → facts → 5 drafts →
  verify: 5 `verified` (4 on the first attempt in 59–85 s, one after a rewrite in 306 s) → publish: 8 ready, 1 `needs_review`
  (the older market draft). Roster check not due (last report 2026-12-08).
- Two drafts covered the same NBA Cup final (stories 241 and 274). Cause: `Spurs` is an ambiguous alias, so
  "Celtics stifle listless Spurs…" counted one team and `same_event` (≥ 2 teams) never fired; also `store_item` only joins an
  article to an existing story, it never merges two stories. Fixed for new items (ADR 013 amendment); the two existing
  stories stay separate. Diagnose such cases by tagging the titles with `kb search --area nba --date D "<title>"`.
- The 26B facts/write stages dominate the run time; budget well over an hour (the service has `TimeoutStartSec=6h`).
- A list-style source article (ESPN "winners, losers…") produced a draft with unrelated items (Knicks, Hornets records);
  it passed verification because every sentence is supported by the sheet. Editorial relevance is not a verifier job.
- Gotcha: `pkill -f "newsroom serve …"` inside a Bash tool call matches the shell's own command line and kills it; use
  `pkill -x newsroom` or the PID.
