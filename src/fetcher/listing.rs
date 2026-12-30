//! Parsing of source listings: RSS/Atom feeds and HTML section pages (pipeline step 1).
//! Only title, link, summary and date are taken here; the body is fetched later
//! for approved items (see `extract`).

use super::Item;
use super::extract::inline_text;
use crate::config::Source;
use anyhow::{Context, Result, anyhow};
use jiff::Timestamp;
use scraper::{Html, Selector};
use std::collections::HashSet;
use url::Url;

/// Items of an RSS/Atom/JSON feed, in feed order, capped at `max_items`.
pub fn parse_feed(src: &Source, body: &str) -> Result<Vec<Item>> {
    let feed = feed_rs::parser::parse(body.as_bytes())
        .with_context(|| format!("cannot parse feed of '{}'", src.name))?;
    let mut seen = HashSet::new();
    let items = feed
        .entries
        .into_iter()
        .filter_map(|e| {
            let link = e
                .links
                .iter()
                .find(|l| l.rel.as_deref().is_none_or(|r| r == "alternate"))
                .or(e.links.first())?;
            let url = link.href.trim().to_string();
            let title = inline_text(&e.title?.content);
            if url.is_empty() || title.is_empty() || !wanted(src, &url) || !seen.insert(url.clone())
            {
                return None;
            }
            let summary = e
                .summary
                .map(|s| s.content)
                .or_else(|| e.content.and_then(|c| c.body))
                .map(|s| inline_text(&s))
                .filter(|s| !s.is_empty());
            let published_at = e.published.or(e.updated).map(|d| d.timestamp());
            Some(item(src, url, title, summary, published_at))
        })
        .take(src.max_items)
        .collect();
    Ok(items)
}

/// Links of an HTML section page matched by the source's `link_selector`.
pub fn parse_listing(src: &Source, page_url: &str, body: &str) -> Result<Vec<Item>> {
    let selector_text = src
        .link_selector
        .as_deref()
        .ok_or_else(|| anyhow!("source '{}' has no link_selector", src.name))?;
    let selector = Selector::parse(selector_text)
        .map_err(|e| anyhow!("invalid link_selector '{selector_text}': {e}"))?;
    let base = Url::parse(page_url)?;
    let doc = Html::parse_document(body);
    let mut seen = HashSet::new();
    let items = doc
        .select(&selector)
        .filter_map(|a| {
            let url = base.join(a.attr("href")?.trim()).ok()?;
            let title = a
                .text()
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if title.is_empty()
                || !matches!(url.scheme(), "http" | "https")
                || !wanted(src, url.as_str())
            {
                return None;
            }
            seen.insert(url.to_string())
                .then(|| item(src, url.to_string(), title, None, None))
        })
        .take(src.max_items)
        .collect();
    Ok(items)
}

/// Applies the source's optional `url_contains` filter.
fn wanted(src: &Source, url: &str) -> bool {
    src.url_contains.as_deref().is_none_or(|f| url.contains(f))
}

fn item(
    src: &Source,
    url: String,
    title: String,
    summary: Option<String>,
    published_at: Option<Timestamp>,
) -> Item {
    Item {
        source: src.name.clone(),
        language: src.language.clone(),
        url,
        title,
        summary,
        published_at,
        body_selector: src.body_selector.clone(),
        body: None,
        game: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SourceKind;

    pub fn source(kind: SourceKind, max_items: usize) -> Source {
        Source {
            name: "Fixture".into(),
            active: true,
            kind,
            language: "en".into(),
            url: "https://news.example/nba/".into(),
            link_selector: Some("article h2 a".into()),
            body_selector: None,
            url_contains: None,
            reader_time: None,
            max_items,
        }
    }

    const RSS: &str = include_str!("../../tests/fixtures/fetcher/feed.rss.xml");
    const ATOM: &str = include_str!("../../tests/fixtures/fetcher/feed.atom.xml");
    const LISTING: &str = include_str!("../../tests/fixtures/fetcher/listing.html");

    #[test]
    fn rss_items() {
        let items = parse_feed(&source(SourceKind::Rss, 30), RSS).unwrap();
        assert_eq!(items.len(), 3);
        let first = &items[0];
        assert_eq!(first.title, "Harbor City Gulls beat Ridge Foxes 112-104");
        assert_eq!(
            first.url,
            "https://news.example/nba/2026/12/07/gulls-foxes.html"
        );
        assert_eq!(
            first.summary.as_deref(),
            Some("Sam Okafor scored 31 points & had 9 rebounds.")
        );
        assert_eq!(
            first.published_at.unwrap().to_string(),
            "2026-12-07T06:10:50Z"
        );
        assert_eq!(
            items[1].url,
            "https://news.example/nba/2026/12/06/foxes-sign.html"
        );
        assert_eq!(
            items[1].published_at.unwrap().to_string(),
            "2026-12-06T19:00:00Z"
        );
        assert!(items[2].published_at.is_none() && items[2].summary.is_none());
    }

    #[test]
    fn rss_respects_max_items() {
        assert_eq!(
            parse_feed(&source(SourceKind::Rss, 2), RSS).unwrap().len(),
            2
        );
    }

    #[test]
    fn url_contains_filters_before_max_items() {
        let mut src = source(SourceKind::Rss, 1);
        src.url_contains = Some("/12/06/".into());
        let items = parse_feed(&src, RSS).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].url,
            "https://news.example/nba/2026/12/06/foxes-sign.html"
        );
        let mut src = source(SourceKind::Html, 30);
        src.url_contains = Some("/12/07/".into());
        let items = parse_listing(&src, "https://news.example/nba/", LISTING).unwrap();
        assert_eq!(items.len(), 1);
    }

    #[test]
    fn atom_items() {
        let items = parse_feed(&source(SourceKind::Rss, 30), ATOM).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].url, "https://news.example/nba/streak.html");
        assert_eq!(items[0].summary.as_deref(), Some("Five wins in a row."));
        assert!(items[0].published_at.is_some());
    }

    #[test]
    fn garbage_feed_is_an_error() {
        assert!(parse_feed(&source(SourceKind::Rss, 30), "<html>nope</html>").is_err());
    }

    #[test]
    fn html_listing_resolves_and_dedups_links() {
        let src = source(SourceKind::Html, 30);
        let items = parse_listing(&src, "https://news.example/nba/", LISTING).unwrap();
        let urls: Vec<_> = items.iter().map(|i| i.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://news.example/nba/2026/12/07/gulls-foxes.html",
                "https://news.example/nba/2026/12/06/foxes-sign.html"
            ]
        );
        assert_eq!(items[0].title, "Gulls beat Foxes");
    }
}
