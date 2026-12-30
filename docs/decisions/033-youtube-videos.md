# 033 — YouTube videos from official channels, matched by KB entities

- **Date:** 2026-12-23
- **Status:** accepted
- **Related:** ADR 028 (export, embeds), ADR 013 (KB entity tagging), ADR 019 (pipeline stages), ADR 020 (`env.local`)

## Context
The consumer app wants every noticia to carry a post on X and a YouTube video (both preferred, at least one).
Embeds so far came only from the source pages: 1 of 4 noticias and 0 crónicas had one on 2026-12-23, and no item
had a video. The sources link few videos, but the league and the 30 teams upload many every day.

## Decision
- **Source**: the YouTube Data API v3 with the user's free key (`YOUTUBE_API_KEY` in the git-ignored `env.local`).
  The channel RSS feeds (`/feeds/videos.xml`) would need no key, but `youtube.com/robots.txt` disallows them, and
  we respect robots.txt. Per area, `[youtube]` in `area.toml` lists the official channel ids (`UC` + 22 characters,
  checked by `config check`; each NBA id was confirmed by its subscriber count, because several team handles belong
  to fan channels).
- **Uploads**: `playlistItems` of each channel's uploads playlist (`UU…`), 50 newest, public only → table `videos`.
  Cost: 1 unit a channel (31 for NBA) per run.
- **Matching** (deterministic, no LLM): the KB `Tagger` finds entities in the story's titles (its reference title
  and every article title) and in the video title. A video fits when they share **both teams** (a game) or
  **a person plus one more entity** (another person or a team). One shared star alone is not enough: the first real
  run linked a LeBron short to a Flagg story and a Kevin Durant highlight to the Nike story. Score = 2 × persons +
  teams; ties go to the earliest video. Window: published from `window_days` (2) before the story's draft day to
  the day after. Up to `max_per_story` (1) videos per story → `story_videos`.
- **Embeddable**: before linking, `videos?part=status` (1 unit per 50 ids) must say `embeddable` and `public`; an
  id the API does not return counts as not embeddable. The answer is stored.
- **Search** (budgeted): stories whose piece type is in `search_piece_types` (noticia) with no video or post yet
  get one `search.list` (100 units) restricted to the area's channels, query = up to two person names of the story,
  at most `search_budget` (15) per run, once per story (`video_searches`). Stories naming only teams are not
  searched: a team name finds any clip of the team. Worst case per run: 31 + 1,500 + a few units; two runs a day
  stay under the free 10,000.
- **Use**: `db.story_media` appends the linked videos as YouTube media (after the articles' own, one per video id),
  so the digest and `export.json` see them like any embed; they carry the video's title and channel.
- **Key handling**: the key goes only in the query string of a dedicated client; errors are reported with
  `without_url()` plus the API's own message, never the URL (the shared `Http` client logs URLs).
- **Pipeline**: new stage `videos` after `verify`, before `publish`, only for areas with `[youtube]`; skipped (not
  failed) without a key; no Ollama needed. Manual: `newsroom videos --area nba`.

## Consequences
- First real run (2026-12-23): 1,550 uploads from 31/31 channels, 10 videos linked to 24 recent stories, 5 searches
  (2 found one). Every crónica of the day got its game's highlights.
- Matches are only as good as the KB: a story whose people are not cards (a general manager, the expansion
  franchise) finds nothing and is not searched. That is the main reason a noticia stays without an embed.
- Links are never removed; a wrong match would need a manual `DELETE FROM story_videos`.
- Video titles stay in the source language (English).

## Amendment (2026-12-30): the video must play in the readers' country
14 of the 45 videos linked so far did not play in Spain: the `FULL GAME HIGHLIGHTS` of the NBA channel are allowed
in 24 countries only. YouTube still reports them as `embeddable`, the only thing we checked.
- `[youtube] region = "ES"` (required): `videos?part=status,contentDetails` (same 1 unit) and `regionRestriction`
  (`allowed` without the region, or `blocked` with it) decide.
- Answers go to `video_checks` (replaces `videos.embeddable`) and are asked again every run: owners can change them.
- Every run also checks the videos the recent stories already have: matched ones that fail are unlinked, so the
  story can get another; the ones embedded in source articles are left out of digest and export (one was blocked).
- Searches pass `regionCode` and `videoEmbeddable`.
- A noticia whose only embed is blocked is now skipped by `embeds_min`. If the stage is skipped or fails, videos
  embedded in articles go out unchecked; matched ones are always checked before linking.
- Cost in coverage: on a copy of the database, 6 recent links were removed and only 1 story got another video. A
  crónica without a video still goes out; no video is better than one the readers cannot play.

## Amendment (2026-12-30): team channels as the source of a game's video
With the NBA channel's highlights blocked, the video of a crónica has to come from the teams, whose titles often
name only the rival ("Cooper Flagg … vs. Miami Heat"). For stories with a finished game (`game_json`, `final`):
- when the title names a team of the game, the team of the channel (KB entities of the channel title) counts as
  named too; a title naming neither team still matches nothing;
- only videos published after the game started fit (a crónica had got the shootaround of that morning).

For every story, ties are now broken by `[youtube] prefer_titles` (NBA: "highlights"), then by the fewest people the
story does not name (game highlights before one player's), then by the earliest. On a copy of the database, 7 of the
8 crónicas of 2026-12-30 got a playable video (1 of them a press conference: that team published no highlights).
Links already stored are not re-ranked.
