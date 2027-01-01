# 028 — Daily digest email

- **Date:** 2026-12-18
- **Status:** accepted
- **Related:** ADR 019 (publish), ADR 021 (dashboard), ADR 027 (manual approval/rejection)

## Context
`publish` only copies drafts to `output/<area>/<day>/ready/`; nothing leaves the machine, but the goal is to send
the day's content every morning. The run finishes around 08:00 and humans need a window to approve or reject
`needs_review` drafts before anything is sent.

## Decision
- New command `newsroom deliver [--area] [--day] [--dry-run] [--force]` and module `deliver.rs`: collects the
  day's `verified` + `approved_manual` drafts (never `needs_review`, `pending` or `rejected`), groups them by
  **section**, renders one HTML + plain-text email and saves it as `digest.html` / `digest.txt` in the day folder.
- Sections are configuration, not code: each writer declares `section` in `profiles.toml` (default "News") and
  `[delivery].section_order` fixes the order. NBA: Resúmenes (recap), Noticias (market), Análisis, Para entender;
  "Previas" is reserved for the preview writer (pending).
- Separate timer `newsroom-deliver.timer` at 08:30 and again at 11:30 Europe/Madrid (the second pass only sends
  late approvals; `Persistent=true`), installed and enabled with
  the daily one from the dashboard. It is a second step, not a stage of `run`, to leave the review window.
- Idempotent **per draft** (amended 2026-12-18; first version was per day): `delivered_items` (migration 5) remembers
  which (story, writer) drafts a digest carried and `deliveries` (migration 4) the last send. A later call the same
  day sends only drafts approved since, as an **update** (subject suffix `update_label`, saved as
  `digest-update.html`); nothing new = no email; `--force` sends everything again. Nothing is recorded on a dry
  run or when the API fails (the command then exits non-zero).
- Transports: `resend` (HTTPS API through the existing `reqwest`, key read from the environment variable named by
  `api_key_env`, loaded from `env.local` like ADR 020, never from `config/`) and `file` (digest only written).
- **Disabled by default**: `[delivery].enabled = false`, recipients empty. Enabling validates transport,
  recipients and sender in `config.rs`. Lead images are hotlinked only with `images = true` (rights stay with
  the source).
- Dashboard: "Preview digest" (`GET /api/digest/<area>`), sent/not-sent state and "Send digest now / again"
  (`POST /api/deliver`) in the edition strip; a "Digest email" card for the timer.

## Alternatives considered
- SMTP (`lettre`) — new dependency plus credentials for a mail server; the HTTP API needs a key only.
- Sending from inside `run` — would mail before a human could review `needs_review` drafts.
- Markdown crate for the HTML — a small block/inline converter covers what the writers produce
  (headings, paragraphs, lists, tables, bold/italic, links) and escapes everything else.

## Consequences
- Until the user sets `to`, `from` and `RESEND_API_KEY` and flips `enabled`, the timer only writes the digest.
- Drafts approved after 08:30 go out in the 11:30 update, or at once with "Send update" in the dashboard; one
  approved after 11:30 waits for the next send. A draft edited or rejected after it was sent is not re-sent/retracted.
- A sender domain must be verified with the provider before real sends work.

## Amendment: JSON export for another app (2026-12-18)
The email is for people; a second consumer app needs structured data, so the export is separate and sends nothing:
`newsroom export --area <id> [--day D]` writes `output/<area>/<day>/export.json`, and the dashboard serves the same
document (`GET /api/export/<area>?day=`, "Download JSON" in the edition strip). It carries the day's `verified` +
`approved_manual` drafts (whole day, independent of delivery state): id, section, title, `body_markdown`, sources,
`image` and the full `media` list (`image`/`youtube`/`tweet`).
- **An image is mandatory**: drafts without one are left out and listed in `skipped_no_image`.
- **Tweet and YouTube are wanted but never invented**: they exist only when the source article carried them, so the
  document reports `coverage` (`has_tweet`, `has_youtube`, `has_tweet_and_youtube`, counts) and each item has `has.*`.
  Making selection prefer stories with embeds is a possible follow-up.
- **The email carries the JSON**: every digest and update has the day's `export.json` attached
  (`newsroom-<area>-<day>.json`, whole day, same document as above, base64 in the Resend `attachments` field) and
  it is also written to `output/<area>/<day>/export.json`. An update therefore attaches the whole day again;
  consumers should key on each item's `id`.

## Amendment: feed v2, phase 1 — piece typing, clean media and embeds (2026-12-22)
The consumer app (ContentCreator → Contentful) asked for a richer feed ("schema_version 2": piece type, teams, game,
embeds with text and anchor, image metadata). Phase 1 ships what we can fill from data we already hold; nothing is
guessed, so fields we cannot fill are left out rather than defaulted.
- **`piece_type` / `subtype` per item**, from area config `[export]` (no area words in code): writer rule, then
  category rule, then `default`. A rule may need a source kind (`requires_source`): NBA `games` is a `cronica` only
  if the story holds an ESPN box score (`results`), `previews` a `pronostico` only with a scoreboard item
  (`schedule`); otherwise `default` (`noticia/general`). `rumour_subtype` is per rule, so an attributed injury
  report stays `lesiones` while a market rumour becomes `rumores`. Validated in `config.rs`.
- **`requires_source` on writer profiles**: `write` skips a writer whose story has no item of that kind. The NBA
  `preview` writer needs `schedule` (story 673, a Josh Hart trade quote, was routed to it).
- **`image_optional`**: piece types exported without a cover (`pronostico`); others are still skipped and listed.
- **`media` carries images only**, deduplicated, each with `role` (`cover` = the item's `image`, else `body`);
  tweets/videos go only in `embeds`, which are deduplicated (683 had the same tweet twice) and carry `id` (`e1`…)
  and `kind`.
- **`schema_version` stays 1** until `teams` and `game` exist (phase 2: structured game data from the ESPN box
  score/scoreboard, team `abbr`/official name on KB cards, the pronóstico slug). Phase 3: embed text/author and a
  literal `anchor`, image credit/size when the source gives them, `featured_player` by an objective rule.

## Amendment: feed v2, phase 2 — game, teams, pronóstico slug; schema_version 2 (2026-12-23)
- **Game data is stored structured** with its article (`articles.game_json`, migration): ESPN event id, US calendar
  day (`America/New_York`; fixed UTC-5 if the tz database is missing), start in UTC, arena, city, status
  (`scheduled` from the scoreboard, `final` from the box score), home/away team name, ESPN abbreviation and score.
  Articles stored before this get it when their source lists them again (only where `game_json` is NULL).
- **`game`**: a piece whose matched `[export]` rule has `requires_source` takes the game of the story's article of
  that kind (box score for a crónica, scoreboard for a pronóstico; scores only when `final`); other pieces `null`.
- **`teams`** (always present, may be empty): game pieces = the game's two teams, home first, `side` home/away;
  other pieces = KB teams named in the title, then the one `plays_for` team (event date) of each player named in
  the title, `side: null`. Teams named only in the body are not "what the piece is about". Name/abbr come from the
  KB team card (`official_name`, else `name`; `abbr`), matched by the feed's name or an alias; without a card, the
  feed's own values. No KB, no title teams.
- **KB team cards** gain optional `abbr` (2–4 uppercase letters, unique) and `official_name` (only when it differs
  from `name`: "LA Clippers"); both team-only. The NBA tricodes were added to the local cards (git-ignored data).
- **Slug templates** per piece type in area config (`[export] slugs`, placeholders `{home} {away} {day} {month}
  {year}`, `month_names` in the output language; validated). `{home}`/`{away}` = last word of the team name
  ("bucks", "magic"); the date is the game day. NBA: `nba-pronostico-{home}-vs-{away}-{day}-{month}-{year}`.
  A piece without a game keeps the title slug.
- **`featured_player` is `null`** until phase 3 gives it an objective rule; the key is present for the consumer.
- **`schema_version` is 2** when the area types pieces (`[export] piece_types`), 1 otherwise.

## Amendment: feed v2, phase 3 — embed details and anchors, image details, featured_player (2026-12-23)
- **What the source page says about its media is stored** with the article (`articles.media`, same column, more
  optional fields): image `width`/`height` (`og:image:width/height`, else the JSON-LD article image), `caption`
  (JSON-LD `caption`, else `og:image:alt`) and `credit` (JSON-LD `creditText`/`copyrightHolder`/`author`); for a
  post or video, the text of the paragraph that links or embeds it (`context`, ≤ 600 chars). Nothing is guessed
  from file names. Posts are deduplicated by their canonical URL (one page linked the same post twice with
  different tracking queries). Rows stored before this read as before, the new fields empty.
- **YouTube** title and channel come from its oEmbed at body download (polite client, best effort). **Posts on X
  are not looked up**: `publish.twitter.com/robots.txt` disallows `/oembed`, and we respect robots.txt. So a
  post's `text` is `null`; its `author` is the `@handle` of its URL and `published_at` is read from its id
  (X ids carry their creation time).
- **Embed `title`** (the consumer requires one) is filled from area templates, `[export] embed_titles` per kind,
  first template whose placeholders (`{author}`, `{title}`) are known; the last must be plain text so a title
  always exists; required when the area types pieces. Not translated or written by a model (zero invention).
- **`anchor`** (embeds and body images): the body sentence, copied literally (it is a substring of
  `body_markdown`), that shares the most names and numbers (capitalised words of 3+ letters, numbers of 2+
  digits) with the post's context paragraph or the video's title, at least two; else `null`. Embeds are ordered
  by their anchor's position, unanchored last; `e1…` ids follow that order. The cover image has no anchor.
- **`featured_player`** (game pieces): for a game not played yet, the better of the two teams' leaders by the same
  ESPN measure from the scoreboard (`rating`, ESPN's season composite; points per game when a team has no rating);
  `null` if a team has none, the measures differ, they tie, or the game is final. The leader is stored inside
  `game_json` (absent in older rows → `null`), not exported in `game`.
- **Open with the consumer**: the deterministic embed title wording; `featured_player` = higher ESPN rating;
  captions stay in the source language (or `null`).

## Amendment (2026-12-23): one digest per content type

- **Problem**: one email mixed every piece; previews came the morning before the games had any context, and a
  type with nothing ready simply did not show, so missing types went unnoticed.
- **Decision**: `[[delivery.digests]]` in `config/global.toml` (id, title, `piece_types`, optional `not_before`
  `HH:MM` local) splits the day by export piece type: **Crónicas** (`cronica`), **Noticias** (`noticia`),
  **Previas** (`pronostico`, `not_before = "16:30"`). Every piece type an active area exports must be in exactly
  one digest (checked by `config check`). Without digests, or for an area that exports no piece types, the
  single digest of before is kept.
- Each digest is its own email: subject and heading carry its title; files `digest-<id>.html/.txt`
  (`digest-<id>-update.*` for updates); the JSON attachment `newsroom-<area>-<day>-<id>.json` holds only its pieces,
  while `export.json` keeps the whole day. Idempotence is still per draft (`delivered_items`), so a digest is an
  update when one of its own pieces already went out today. No migration.
- A scheduled `deliver` skips a digest of today before its `not_before`; `--digest <id>` (one digest only),
  `--force` or another day send it anyway. The dashboard shows one row per digest with preview and send buttons.
- Timers (with the ADR 019 amendment): deliver at 09:00, 11:30 (late approvals) and 17:00 (previews of the 15:00
  run, plus updates).

## Amendment (2026-12-23): story-wide media and a minimum of embeds per type

- **Media of the whole story**: a piece's media used to come only from its draft front matter (the main article).
  Now the draft's media come first, then those of the story's other articles and the videos matched to it
  (ADR 033), deduplicated by URL, by canonical post URL and by YouTube video id. All of it comes from sources about
  the same event or from the official channels, so nothing is made up.
- **`[export] embeds_min`** per piece type (NBA: `noticia = 1`): a piece needs that many distinct posts on X or
  YouTube videos to be exported or emailed; it is left out with the reason "no post on X or YouTube video". Keys
  must be piece types and values above 0 (`config check`).
- `export.json` adds `skipped` (every left-out piece with its reason) next to `skipped_no_image` (kept for the
  consumer), and `coverage.items_with_tweet_and_youtube`.
- First day (2026-12-23): crónicas with a video went from 0/4 to 4/4. Noticias: 1 of 4 kept; the other 3 had no post
  and name no person the KB knows (a GM, the expansion franchise), so no video matched or was searched.

## Amendment (2027-01-01): main news goes out without an embed
`embeds_min` left the biggest stories out of the export (the Anthony Davis trade, DeRozan's release): of the 33 noticias
skipped between 2026-12-23 and 2027-01-01, 15 had an editor score of 9. `[export] embeds_optional_from` (piece type →
score; NBA `noticia = 9`) lifts the embed rule from that score on; lower-scored noticias still need one, and the image
stays mandatory. The score is the one of the evaluation that gives the story its category (`db::story_score`). Those
items carry `embeds: []`; `schema_version` does not change. `config check`: the type needs an `embeds_min` rule, 1–10.
