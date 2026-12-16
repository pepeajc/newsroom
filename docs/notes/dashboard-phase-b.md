# Dashboard Phase B — Multimedia extraction and display

_Implemented: 2026-12-16_

## Summary

Added multimedia extraction to the fetcher, storage in the database, inclusion in draft front matter, and rendering in the dashboard. Drafts now show images, YouTube videos, and X/Twitter posts alongside the text.

## What was added

### Backend

#### Extractor (`src/fetcher/extract.rs`)

- **New types:**
  - `MediaItem { kind, url, caption? }` — a multimedia item extracted from an article
  - `MediaKind` enum: `Image`, `YouTube`, `Tweet`

- **New function `extract_media(doc: &Html) -> Vec<MediaItem>`:**
  - Extracts `og:image` as the main thumbnail (image)
  - Extracts YouTube videos from `<iframe src="youtube.com/embed/...">` and `<a href="youtube.com/watch?v=...">`
  - Extracts X/Twitter posts from `<a href="x.com/.../status/...">` and `<a href="twitter.com/.../status/...">`
  - Normalizes tweet URLs to canonical `https://x.com/<user>/status/<id>` form
  - Deduplicates YouTube videos (same video ID from embed and link = one item)
  - Only captures URLs; nothing is downloaded

- **Helper functions:**
  - `youtube_video_id(url)` — extracts video ID from embed or watch URLs
  - `is_tweet_url(url)` — checks if a URL points to a tweet
  - `normalize_tweet_url(url)` — normalizes twitter.com/x.com URLs to x.com

- **Extended `Extracted` struct** with `media: Vec<MediaItem>` field

#### Database (`src/db.rs`)

- **New migration (v3):** Adds `media TEXT DEFAULT '[]'` column to `articles` table
- **Modified `save_body()`:** Now accepts `media_json: &str` parameter and stores it
- **New method `article_media(article_id)`:** Reads the media JSON for an article

#### Pipeline (`src/facts.rs`)

- **Modified body download:** Serializes `ex.media` to JSON and passes it to `db.save_body()`

#### Writer (`src/writer.rs`)

- **Modified `render()`:** Accepts `media_json` parameter and includes it in the draft front matter as YAML:
  ```yaml
  media:
    - kind: "image"
      url: "https://..."
    - kind: "youtube"
      url: "https://www.youtube.com/watch?v=..."
    - kind: "tweet"
      url: "https://x.com/user/status/123"
      caption: "Optional caption"
  ```
- **Modified `one()`:** Reads media from DB and passes it to `render()`

#### Dashboard (`src/serve.rs`)

- **New types:**
  - `MediaView { kind, url, caption? }` — media item for the API
  - Extended `DraftView` with `media: Vec<MediaView>` field

- **New function `parse_media(fm_value)`:** Parses the `media:` YAML from front matter

- **Updated CSP:** Added `img-src https: data:` and `frame-src https://www.youtube.com` to allow external images and YouTube embeds

### Frontend (`src/web/index.html`)

- **Extended `renderDraftCard()`:** Renders media items after sources and before the body:
  - **Images:** `<img>` with lazy loading, max-width 100%, max-height 400px
  - **YouTube:** `<iframe>` embed with 16:9 aspect ratio
  - **Tweets:** Link button with Twitter/X branding (dark blue background)

- **New CSS:**
  - `.draft-media` — flex container for media items
  - `.draft-media-image` — responsive image styling
  - `.draft-media-video` — YouTube embed with aspect-ratio
  - `.draft-media-tweet` — Twitter/X link button styling

## How it works

1. **Fetch stage:** When downloading an article body, the extractor also captures multimedia URLs from the HTML (og:image, YouTube embeds/links, tweet links)
2. **Facts stage:** The extracted media is serialized to JSON and stored in the `articles.media` column
3. **Write stage:** When generating a draft, the writer reads the media from the DB and includes it in the front matter
4. **Dashboard:** When displaying a draft, the frontend reads the `media` field from the API and renders images, YouTube embeds, and tweet links

## Testing

- **6 new tests** for multimedia extraction:
  - `extracts_og_image_as_main_thumbnail` — verifies og:image extraction
  - `extracts_youtube_embeds` — verifies YouTube embed and link extraction
  - `extracts_tweet_urls_from_links` — verifies tweet URL extraction and normalization
  - `deduplicates_youtube_videos` — verifies deduplication of same video
  - `youtube_video_id_extraction` — unit tests for video ID parsing
  - `tweet_url_normalization` — unit tests for URL normalization

- **149 tests total** (143 existing + 6 new), all passing

## Known limitations

1. **Images:** Only `og:image` is extracted. Inline article images are not captured (they're often small thumbnails, logos, or UI elements that aren't useful)
2. **YouTube:** Extracts video URLs but not titles or thumbnails (would require YouTube API)
3. **Tweets:** Only extracts URLs, not the tweet content or media (would require Twitter/X API or oEmbed)
4. **No captions:** The extractor doesn't try to extract image captions or alt text (except for og:image which has no caption)
5. **CSP restrictions:** Images can be loaded from any HTTPS source, but only YouTube embeds are allowed in iframes. Other video platforms (Vimeo, Dailymotion) would need CSP updates
6. **Existing drafts:** Drafts generated before this change don't have media. Only new drafts will include multimedia

## Future improvements

- Extract inline article images (with smarter filtering to avoid UI elements)
- Use oEmbed API to get tweet content and thumbnails
- Add support for other video platforms (Vimeo, Dailymotion)
- Extract and store image captions/alt text
- Generate image thumbnails server-side for faster loading
- Add image gallery/carousel UI for articles with multiple images
