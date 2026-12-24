# 034 — `run` does the game chronicles first

- **Date:** 2026-12-24
- **Status:** accepted

## Context
On 2026-12-24 the 07:00 run took 3 h 05 (19 stories): it does every fact sheet, then every draft, then every check, so
nothing was ready at 09:00 and all digests went out at 11:30. The chronicles are the piece that must arrive first.

## Decision
- `[general] first_pass = "<source kind>"` (NBA: `results`). `run` then does two passes in one process: first fetch →
  evaluate → facts → write → verify → videos → publish for stories holding an article of that kind only, then the
  normal full pass, with a new fetch. Areas without the key do one pass as before.
- In the first pass the editor judges only articles of that kind and only those stories can take a slot, so box scores
  fill the `games` quota (8) before press recaps do.
- Timers: run 06:30 + 15:00; deliver 09:00 (crónicas), 10:30 (noticias), 11:30 (late approvals), 17:00 (previas).
- Selection discards a waiting story that none of its writers can write (`requires_source`): "Suns Reveal Starting
  Lineup" had taken a `previews` slot from Nuggets–Warriors and was then skipped by `write`.
- `preview` word range 120 → **70** minimum: all 4 previews of the day were fully supported with 83–101 words from
  ~7 facts, and were held back by length alone (ADR 024 reasoning).

## Alternatives considered
- Two timers (chronicles, then news) — the second has to guess when the first ends; overlap would share one GPU.
- Only moving the 09:00 email later — the chronicles would still wait for the news.

## Consequences
- Estimate from that day's log: ~12 min per chronicle, so 8 are ready around 08:20 and the rest by about 09:45. To
  observe in the next runs.
- Games that end after the 06:30 fetch enter in the second pass, only if the `games` quota still has slots.
- Open: the editor scored 4 of that day's 15 box scores 4 although its instructions say 8; those games get no chronicle.
