//! Full-text extraction from an article page (pipeline step 5, docs/PLAN.md §1).
//!
//! Order: JSON-LD `articleBody` → configured `body_selector` → automatic heuristic.
//! Embedded social posts, captions and scripts are always removed: the facts model
//! once attributed a 2016 tweet to the current game (docs/notes/benchmarks.md, finding 7).

use anyhow::{Result, anyhow, bail};
use scraper::{ElementRef, Html, Node, Selector};
use std::collections::HashMap;
use std::sync::LazyLock;

/// Bodies shorter than this are treated as "not found" (teasers, paywall stubs).
pub const MIN_BODY_CHARS: usize = 300;

/// Elements whose content is never article text.
const STRIP: &str = "script, style, noscript, template, iframe, svg, figcaption, aside, nav, \
    header, footer, form, button, \
    blockquote.twitter-tweet, blockquote.instagram-media, blockquote.tiktok-embed, \
    .twitter-tweet, .tweet-wrapper, .instagram-media, .tiktok-embed, .social-embed";

static STRIP_SEL: LazyLock<Selector> = LazyLock::new(|| sel(STRIP));
static LD_SEL: LazyLock<Selector> = LazyLock::new(|| sel(r#"script[type="application/ld+json"]"#));
static P_SEL: LazyLock<Selector> = LazyLock::new(|| sel("p"));

fn sel(s: &str) -> Selector {
    Selector::parse(s).expect("static selector")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    JsonLd,
    Selector,
    Auto,
}

impl std::fmt::Display for Method {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Method::JsonLd => "json-ld",
            Method::Selector => "selector",
            Method::Auto => "auto",
        })
    }
}

#[derive(Debug)]
pub struct Extracted {
    /// Plain text, paragraphs separated by a blank line.
    pub text: String,
    pub method: Method,
    /// Multimedia items found in the page (images, YouTube, tweets). Not downloaded.
    pub media: Vec<MediaItem>,
}

/// A multimedia item extracted from an article page, with what the page itself says about it (stored as
/// `articles.media` JSON; every field but `kind`/`url` is optional and absent in older rows).
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct MediaItem {
    pub kind: MediaKind,
    pub url: String,
    #[serde(default)]
    pub caption: Option<String>,
    /// Image size in pixels (`og:image:width`/`height` or the JSON-LD image).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// Photographer or agency, when the page's JSON-LD names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit: Option<String>,
    /// The source paragraph that links or embeds it: what the source says the post is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    /// Video title and channel (YouTube oEmbed, filled at body download).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    #[default]
    Image,
    YouTube,
    Tweet,
}

impl std::fmt::Display for MediaKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            MediaKind::Image => "image",
            MediaKind::YouTube => "youtube",
            MediaKind::Tweet => "tweet",
        })
    }
}

/// Extracts the article body from a full HTML page.
pub fn extract(html: &str, body_selector: Option<&str>) -> Result<Extracted> {
    let doc = Html::parse_document(html);
    let media = extract_media(&doc);

    if let Some(text) = from_json_ld(&doc).filter(|t| long_enough(t)) {
        return Ok(Extracted {
            text,
            method: Method::JsonLd,
            media,
        });
    }
    if let Some(s) = body_selector {
        let selector =
            Selector::parse(s).map_err(|e| anyhow!("invalid body_selector '{s}': {e}"))?;
        let text = from_selector(&doc, &selector);
        if long_enough(&text) {
            return Ok(Extracted {
                text,
                method: Method::Selector,
                media,
            });
        }
    }
    let text = auto(&doc);
    if long_enough(&text) {
        return Ok(Extracted {
            text,
            method: Method::Auto,
            media,
        });
    }
    bail!(
        "no article body found (JSON-LD, selector and auto extraction all < {MIN_BODY_CHARS} chars)"
    )
}

fn long_enough(text: &str) -> bool {
    text.chars().count() >= MIN_BODY_CHARS
}

// ---------------------------------------------------------------- JSON-LD

/// Longest `articleBody` found in any JSON-LD block (broken blocks are skipped).
fn from_json_ld(doc: &Html) -> Option<String> {
    let mut best: Option<String> = None;
    for script in doc.select(&LD_SEL) {
        let raw: String = script.text().collect();
        let Ok(value) = serde_json::from_str::<serde_json::Value>(raw.trim()) else {
            continue;
        };
        let mut stack = vec![&value];
        while let Some(v) = stack.pop() {
            match v {
                serde_json::Value::Array(items) => stack.extend(items),
                serde_json::Value::Object(map) => {
                    if let Some(serde_json::Value::String(body)) = map.get("articleBody")
                        && best.as_ref().is_none_or(|b| body.len() > b.len())
                    {
                        best = Some(body.clone());
                    }
                    stack.extend(map.values());
                }
                _ => {}
            }
        }
    }
    best.map(|body| {
        if !body.contains('<') {
            return clean(&body);
        }
        // Some sites put HTML inside articleBody.
        let paragraphs = from_selector(&Html::parse_fragment(&body), &P_SEL);
        if paragraphs.is_empty() {
            clean(&fragment_text(&body))
        } else {
            paragraphs
        }
    })
}

fn fragment_text(html: &str) -> String {
    let frag = Html::parse_fragment(html);
    let mut out = String::new();
    push_text(frag.root_element(), &mut out);
    out
}

// ---------------------------------------------------------------- selector

/// Text of every element matching `selector`, skipping stripped subtrees.
fn from_selector(doc: &Html, selector: &Selector) -> String {
    let blocks: Vec<String> = doc
        .select(selector)
        .filter(|el| !inside_stripped(el))
        .map(|el| {
            let mut s = String::new();
            push_text(el, &mut s);
            s
        })
        .collect();
    clean(&blocks.join("\n\n"))
}

fn inside_stripped(el: &ElementRef) -> bool {
    STRIP_SEL.matches(el)
        || el
            .ancestors()
            .filter_map(ElementRef::wrap)
            .any(|a| STRIP_SEL.matches(&a))
}

/// Appends the visible text of `el`, skipping stripped descendants.
/// `<br>` and block-level children become line breaks.
fn push_text(el: ElementRef, out: &mut String) {
    for child in el.children() {
        match child.value() {
            Node::Text(t) => out.push_str(t),
            Node::Element(e) => {
                let Some(child_el) = ElementRef::wrap(child) else {
                    continue;
                };
                if STRIP_SEL.matches(&child_el) {
                    continue;
                }
                match e.name() {
                    "br" => out.push('\n'),
                    "p" | "div" | "li" | "h1" | "h2" | "h3" | "h4" | "section" => {
                        out.push_str("\n\n");
                        push_text(child_el, out);
                        out.push_str("\n\n");
                    }
                    _ => push_text(child_el, out),
                }
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------- auto

/// Readability-style heuristic: the element whose direct `<p>` children hold the
/// most text is the article; its paragraphs are returned in document order.
fn auto(doc: &Html) -> String {
    let paragraphs: Vec<ElementRef> = doc.select(&P_SEL).filter(|p| !inside_stripped(p)).collect();
    let mut score: HashMap<_, usize> = HashMap::new();
    for p in &paragraphs {
        if let Some(parent) = p.parent() {
            let len = p.text().map(str::len).sum::<usize>();
            *score.entry(parent.id()).or_default() += len;
        }
    }
    let Some((&best, _)) = score.iter().max_by_key(|(_, len)| **len) else {
        return String::new();
    };
    let blocks: Vec<String> = paragraphs
        .iter()
        .filter(|p| p.parent().map(|x| x.id()) == Some(best))
        .map(|p| {
            let mut s = String::new();
            push_text(*p, &mut s);
            s
        })
        .collect();
    clean(&blocks.join("\n\n"))
}

// ---------------------------------------------------------------- multimedia

static OG_IMAGE_SEL: LazyLock<Selector> = LazyLock::new(|| sel(r#"meta[property="og:image"]"#));
static TWITTER_IMAGE_SEL: LazyLock<Selector> =
    LazyLock::new(|| sel(r#"meta[name="twitter:image"]"#));
static LINK_SEL: LazyLock<Selector> = LazyLock::new(|| sel("a[href]"));
static IFRAME_SEL: LazyLock<Selector> = LazyLock::new(|| sel("iframe[src]"));

/// Extracts multimedia items from an HTML page (images, YouTube, tweets).
/// Only URLs are captured; nothing is downloaded.
fn extract_media(doc: &Html) -> Vec<MediaItem> {
    let mut items = Vec::new();
    let mut seen = std::collections::HashSet::new();

    // 1. og:image — the main thumbnail of the article
    if let Some(url) = doc
        .select(&OG_IMAGE_SEL)
        .next()
        .and_then(|el| el.value().attr("content"))
        .map(|s| s.to_string())
        .filter(|u| !u.is_empty())
        && seen.insert(format!("og:{url}"))
    {
        items.push(image_item(doc, url));
    }

    // 2. twitter:image — fallback if no og:image
    if items.is_empty()
        && let Some(url) = doc
            .select(&TWITTER_IMAGE_SEL)
            .next()
            .and_then(|el| el.value().attr("content"))
            .map(|s| s.to_string())
            .filter(|u| !u.is_empty())
    {
        items.push(image_item(doc, url));
    }

    // 3. YouTube embeds (iframes)
    for el in doc.select(&IFRAME_SEL) {
        if let Some(src) = el.value().attr("src")
            && let Some(video_id) = youtube_video_id(src)
            && seen.insert(format!("yt:{video_id}"))
        {
            items.push(MediaItem {
                kind: MediaKind::YouTube,
                url: format!("https://www.youtube.com/watch?v={video_id}"),
                context: context(el),
                ..Default::default()
            });
        }
    }

    // 4. Links to YouTube and X/Twitter posts
    for el in doc.select(&LINK_SEL) {
        if let Some(href) = el.value().attr("href") {
            // YouTube links
            if let Some(video_id) = youtube_video_id(href)
                && seen.insert(format!("yt:{video_id}"))
            {
                items.push(MediaItem {
                    kind: MediaKind::YouTube,
                    url: format!("https://www.youtube.com/watch?v={video_id}"),
                    context: context(el),
                    ..Default::default()
                });
            }
            // X/Twitter posts
            // Keyed by the canonical URL: one page linked the same post with two tracking queries.
            if is_tweet_url(href) {
                let canonical = normalize_tweet_url(href);
                if seen.insert(format!("tw:{canonical}")) {
                    items.push(MediaItem {
                        kind: MediaKind::Tweet,
                        url: canonical,
                        context: context(el),
                        ..Default::default()
                    });
                }
            }
        }
    }

    items
}

static META_SEL: LazyLock<Selector> = LazyLock::new(|| sel("meta[property], meta[name]"));
static BLOCK_TAGS: &[&str] = &["p", "li", "blockquote", "figure", "h2", "h3", "td"];

/// The cover image with the size, caption and credit the page states: `og:image:*` meta tags first, then the
/// JSON-LD article `image`. Nothing is guessed from the file name.
fn image_item(doc: &Html, url: String) -> MediaItem {
    let meta = |names: &[&str]| {
        doc.select(&META_SEL).find_map(|m| {
            let v = m.value();
            let key = v.attr("property").or_else(|| v.attr("name"))?;
            names
                .contains(&key)
                .then(|| v.attr("content"))
                .flatten()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
    };
    let num = |s: Option<String>| s.and_then(|s| s.parse::<u32>().ok()).filter(|n| *n > 0);
    let ld = ld_image(doc);
    let ld_str = |k: &str| {
        ld.as_ref()
            .and_then(|i| i[k].as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let ld_num = |k: &str| {
        ld.as_ref().and_then(|i| match &i[k] {
            serde_json::Value::String(s) => s.parse::<u32>().ok(),
            v => v.as_u64().and_then(|n| u32::try_from(n).ok()),
        })
    };
    let ld_credit = ld.as_ref().and_then(|i| {
        ["creditText", "copyrightHolder", "author"]
            .iter()
            .find_map(|k| match &i[*k] {
                serde_json::Value::String(s) => Some(s.trim().to_string()),
                v => v["name"].as_str().map(|s| s.trim().to_string()),
            })
    });
    MediaItem {
        kind: MediaKind::Image,
        url,
        caption: ld_str("caption").or_else(|| meta(&["og:image:alt", "twitter:image:alt"])),
        width: num(meta(&["og:image:width"])).or_else(|| ld_num("width")),
        height: num(meta(&["og:image:height"])).or_else(|| ld_num("height")),
        credit: ld_credit.filter(|s| !s.is_empty()),
        ..Default::default()
    }
}

/// The JSON-LD article's own `image` (an object, or the first of a list), not logos.
fn ld_image(doc: &Html) -> Option<serde_json::Value> {
    for script in doc.select(&LD_SEL) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&script.text().collect::<String>())
        else {
            continue;
        };
        let nodes = match &v {
            serde_json::Value::Array(a) => a.clone(),
            _ => match v.get("@graph") {
                Some(serde_json::Value::Array(g)) => g.clone(),
                _ => vec![v.clone()],
            },
        };
        for n in nodes {
            let is_article = n.get("articleBody").is_some()
                || n["@type"].as_str().is_some_and(|t| t.contains("Article"));
            let img = match &n["image"] {
                serde_json::Value::Array(a) => a.first().cloned(),
                o @ serde_json::Value::Object(_) => Some(o.clone()),
                _ => None,
            };
            if is_article && img.is_some() {
                return img;
            }
        }
    }
    None
}

/// Text of the nearest paragraph-like block around a link or embed (at most 600 characters).
fn context(el: ElementRef) -> Option<String> {
    let block = el
        .ancestors()
        .filter_map(ElementRef::wrap)
        .find(|a| BLOCK_TAGS.contains(&a.value().name()))?;
    let text = block.text().collect::<String>();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text: String = text.chars().take(600).collect();
    (text.chars().filter(|c| c.is_alphanumeric()).count() > 10).then_some(text)
}

/// Extracts the YouTube video ID from a URL (embed or watch).
pub fn youtube_video_id(url: &str) -> Option<String> {
    // https://www.youtube.com/embed/<ID>
    if let Some(rest) = url.split("youtube.com/embed/").nth(1) {
        let id = rest.split(['?', '/', '&', '"']).next()?;
        if !id.is_empty() {
            return Some(id.to_string());
        }
    }
    // https://www.youtube.com/watch?v=<ID>
    if url.contains("youtube.com/watch") {
        for pair in url.split('?').nth(1)?.split('&') {
            if let Some(id) = pair.strip_prefix("v=")
                && !id.is_empty()
            {
                return Some(id.to_string());
            }
        }
    }
    None
}

/// Checks whether a URL points to a tweet/post on X or Twitter.
fn is_tweet_url(url: &str) -> bool {
    (url.contains("x.com/") || url.contains("twitter.com/")) && url.contains("/status/")
}

/// Normalizes a tweet URL to the canonical `https://x.com/<user>/status/<id>` form.
pub fn normalize_tweet_url(url: &str) -> String {
    // Strip protocol and leading www
    let stripped = url
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_start_matches("www.");
    // Replace twitter.com with x.com
    let normalized = stripped.replace("twitter.com/", "x.com/");
    // Strip trailing query/fragment
    let clean = normalized.split(['?', '#']).next().unwrap_or(&normalized);
    format!("https://{clean}")
}

// ---------------------------------------------------------------- cleanup

/// Normalises whitespace: one paragraph per blank-line-separated block, single
/// spaces inside lines, no empty or repeated paragraphs.
pub fn clean(text: &str) -> String {
    let mut paragraphs: Vec<String> = Vec::new();
    for block in text.split("\n\n") {
        let lines: Vec<String> = block
            .lines()
            .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|l| !l.is_empty())
            .collect();
        if lines.is_empty() {
            continue;
        }
        let para = lines.join("\n");
        if !paragraphs.contains(&para) {
            paragraphs.push(para);
        }
    }
    paragraphs.join("\n\n")
}

/// Collapses an HTML snippet (feed titles/summaries) into one line of plain text.
pub fn inline_text(html: &str) -> String {
    fragment_text(html)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const JSONLD: &str = include_str!("../../tests/fixtures/fetcher/article_jsonld.html");
    const SELECTOR: &str = include_str!("../../tests/fixtures/fetcher/article_selector.html");
    const AUTO: &str = include_str!("../../tests/fixtures/fetcher/article_auto.html");

    #[test]
    fn media_keeps_what_the_page_states_and_one_entry_per_post() {
        let html = r#"<html><head>
            <meta property="og:image" content="https://i.test/a_1296x729_16-9.jpg">
            <meta property="og:image:width" content="1296"><meta property="og:image:height" content="729">
            <script type="application/ld+json">{"@type":"NewsArticle","image":{"@type":"ImageObject",
              "url":"https://i.test/a.jpg","caption":"Davis dunks","creditText":"AP Photo"}}</script>
            </head><body>
            <p>As <a href="https://x.com/Boardroom/status/1870000000000000000?s=20">Boardroom reported</a>, Davis is back.</p>
            <p><a href="https://twitter.com/Boardroom/status/1870000000000000000?ref=abc">again</a></p>
            </body></html>"#;
        let doc = Html::parse_document(html);
        let media = extract_media(&doc);
        let img = &media[0];
        assert_eq!((img.width, img.height), (Some(1296), Some(729)));
        assert_eq!(img.caption.as_deref(), Some("Davis dunks"));
        assert_eq!(img.credit.as_deref(), Some("AP Photo"));
        let posts: Vec<_> = media
            .iter()
            .filter(|m| m.kind == MediaKind::Tweet)
            .collect();
        assert_eq!(posts.len(), 1, "{media:?}");
        assert_eq!(
            posts[0].url,
            "https://x.com/Boardroom/status/1870000000000000000"
        );
        assert_eq!(
            posts[0].context.as_deref(),
            Some("As Boardroom reported, Davis is back.")
        );
        // Stored rows from before these fields still read.
        let old: Vec<MediaItem> =
            serde_json::from_str(r#"[{"kind":"tweet","url":"u","caption":null}]"#).unwrap();
        assert_eq!(old[0].kind, MediaKind::Tweet);
    }

    #[test]
    fn json_ld_wins_and_is_cleaned() {
        let ex = extract(JSONLD, Some("div.cuerpo p")).unwrap();
        assert_eq!(ex.method, Method::JsonLd);
        assert!(ex.text.starts_with("Los Harbor City Gulls vencieron"));
        assert!(ex.text.contains("\n\nSam Okafor fue"));
        assert!(ex.text.contains(" Los Foxes encadenan"), "{}", ex.text);
        assert!(!ex.text.contains("scraped from HTML"));
    }

    #[test]
    fn selector_strips_embeds_captions_and_scripts() {
        let ex = extract(SELECTOR, Some("div.article-body p")).unwrap();
        assert_eq!(ex.method, Method::Selector);
        let t = &ex.text;
        assert!(t.starts_with("The Harbor City Gulls beat"));
        assert!(t.contains("Sam Okafor led all scorers"));
        assert!(t.contains("three straight\nand dropped"));
        for bad in [
            "43 PTS",
            "Photo agency",
            "tracking",
            "Site header",
            "Copyright",
        ] {
            assert!(!t.contains(bad), "'{bad}' leaked into: {t}");
        }
        assert_eq!(t.matches("\n\n").count(), 2, "{t}");
    }

    #[test]
    fn selector_on_container_also_strips_embeds() {
        let ex = extract(SELECTOR, Some("div.article-body")).unwrap();
        assert!(!ex.text.contains("43 PTS"));
        assert!(!ex.text.contains("tracking"));
        assert!(ex.text.contains("Leo Brandt"));
    }

    #[test]
    fn short_json_ld_falls_back_to_auto() {
        let ex = extract(AUTO, None).unwrap();
        assert_eq!(ex.method, Method::Auto);
        assert!(ex.text.starts_with("The Harbor City Gulls"));
        assert!(ex.text.contains("difficult road trip"));
        for bad in ["Instagram", "Most read", "Copyright", "Too short"] {
            assert!(!ex.text.contains(bad), "'{bad}' leaked into: {}", ex.text);
        }
    }

    #[test]
    fn auto_works_without_selector_on_selector_page() {
        let ex = extract(SELECTOR, None).unwrap();
        assert_eq!(ex.method, Method::Auto);
        assert!(!ex.text.contains("43 PTS"));
    }

    #[test]
    fn empty_page_is_an_error() {
        assert!(extract("<html><body><p>Hi</p></body></html>", None).is_err());
    }

    #[test]
    fn invalid_selector_is_an_error() {
        let err = extract(SELECTOR, Some("div[")).unwrap_err();
        assert!(err.to_string().contains("invalid body_selector"));
    }

    #[test]
    fn json_ld_body_with_html() {
        let body = "<p>".to_string()
            + &"Primer párrafo con datos. ".repeat(10)
            + "</p><p>"
            + &"Segundo párrafo. ".repeat(10)
            + "</p>";
        let page = format!(
            r#"<html><head><script type="application/ld+json">{}</script></head></html>"#,
            serde_json::json!({"@type": "NewsArticle", "articleBody": body})
        );
        let ex = extract(&page, None).unwrap();
        assert_eq!(ex.method, Method::JsonLd);
        assert!(!ex.text.contains("<p>"));
        assert_eq!(ex.text.matches("\n\n").count(), 1);
    }

    #[test]
    fn inline_text_decodes_and_collapses() {
        assert_eq!(
            inline_text("<p>Sam <b>Okafor</b>\n scored &amp; won</p>"),
            "Sam Okafor scored & won"
        );
    }

    #[test]
    fn extracts_og_image_as_main_thumbnail() {
        let body_text = "This is article text. ".repeat(20);
        let html = format!(
            r#"<html><head>
            <meta property="og:image" content="https://example.com/photo.jpg">
        </head><body>
            <p>{}</p>
        </body></html>"#,
            body_text
        );
        let ex = extract(&html, None).unwrap();
        assert_eq!(ex.media.len(), 1);
        assert_eq!(ex.media[0].kind, MediaKind::Image);
        assert_eq!(ex.media[0].url, "https://example.com/photo.jpg");
    }

    #[test]
    fn extracts_youtube_embeds() {
        let body_text = "This is article text. ".repeat(20);
        let html = format!(
            r#"<html><body>
            <p>{}</p>
            <iframe src="https://www.youtube.com/embed/dQw4w9WgXcQ"></iframe>
            <a href="https://www.youtube.com/watch?v=abc123XYZ">Another video</a>
        </body></html>"#,
            body_text
        );
        let ex = extract(&html, None).unwrap();
        let yt: Vec<_> = ex
            .media
            .iter()
            .filter(|m| m.kind == MediaKind::YouTube)
            .collect();
        assert_eq!(yt.len(), 2);
        assert!(yt[0].url.contains("dQw4w9WgXcQ"));
        assert!(yt[1].url.contains("abc123XYZ"));
    }

    #[test]
    fn extracts_tweet_urls_from_links() {
        let body_text = "This is article text. ".repeat(20);
        let html = format!(
            r#"<html><body>
            <p>{}</p>
            <a href="https://twitter.com/NBA/status/1234567890">Tweet 1</a>
            <a href="https://x.com/ESPNNBA/status/9876543210">Tweet 2</a>
        </body></html>"#,
            body_text
        );
        let ex = extract(&html, None).unwrap();
        let tweets: Vec<_> = ex
            .media
            .iter()
            .filter(|m| m.kind == MediaKind::Tweet)
            .collect();
        assert_eq!(tweets.len(), 2);
        // Both normalized to x.com
        assert!(tweets[0].url.starts_with("https://x.com/"));
        assert!(tweets[1].url.starts_with("https://x.com/"));
    }

    #[test]
    fn deduplicates_youtube_videos() {
        let body_text = "This is article text. ".repeat(20);
        let html = format!(
            r#"<html><body>
            <p>{}</p>
            <iframe src="https://www.youtube.com/embed/same_id"></iframe>
            <a href="https://www.youtube.com/watch?v=same_id">Same video</a>
        </body></html>"#,
            body_text
        );
        let ex = extract(&html, None).unwrap();
        let yt: Vec<_> = ex
            .media
            .iter()
            .filter(|m| m.kind == MediaKind::YouTube)
            .collect();
        assert_eq!(yt.len(), 1);
    }

    #[test]
    fn youtube_video_id_extraction() {
        assert_eq!(
            youtube_video_id("https://www.youtube.com/embed/dQw4w9WgXcQ"),
            Some("dQw4w9WgXcQ".into())
        );
        assert_eq!(
            youtube_video_id("https://www.youtube.com/watch?v=abc123"),
            Some("abc123".into())
        );
        assert_eq!(
            youtube_video_id("https://www.youtube.com/watch?v=abc123&t=10"),
            Some("abc123".into())
        );
        assert_eq!(youtube_video_id("https://example.com/not-youtube"), None);
    }

    #[test]
    fn tweet_url_normalization() {
        assert_eq!(
            normalize_tweet_url("https://twitter.com/NBA/status/123"),
            "https://x.com/NBA/status/123"
        );
        assert_eq!(
            normalize_tweet_url("http://www.x.com/user/status/456?ref=src"),
            "https://x.com/user/status/456"
        );
    }
}
