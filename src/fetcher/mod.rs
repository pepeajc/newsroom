//! Fetcher (pipeline steps 1 and 5, docs/PLAN.md §1): source listings and article bodies.
//! Persistence and dedup live in `db.rs` and `dedup.rs`.

pub mod extract;
mod http;
mod listing;
pub mod schedule;

pub use http::Http;

use crate::config::{Area, Source, SourceKind};
use anyhow::Result;
use extract::Extracted;
use jiff::Timestamp;

/// One entry of a source listing (no body yet).
#[derive(Debug, Clone)]
pub struct Item {
    pub source: String,
    pub language: String,
    pub url: String,
    pub title: String,
    pub summary: Option<String>,
    pub published_at: Option<Timestamp>,
    /// Copied from the source so the body can be extracted later without the config.
    pub body_selector: Option<String>,
    /// Body supplied by the source itself (`schedule` sources); `None` = download the article page later.
    pub body: Option<String>,
    /// Structured game data (`schedule` / `results` sources), stored with the article for the export.
    pub game: Option<schedule::Game>,
}

/// Listing result of one source; a failing source never aborts the others.
pub struct SourceResult<'a> {
    pub source: &'a Source,
    pub items: Result<Vec<Item>>,
}

/// Fetches every active source of `area` concurrently (rate-limited per host by `http`).
pub async fn fetch_area<'a>(http: &Http, area: &'a Area) -> Vec<SourceResult<'a>> {
    let tasks = area
        .sources
        .iter()
        .filter(|s| s.active)
        .map(|source| async move {
            SourceResult {
                source,
                items: fetch_source(http, source).await,
            }
        });
    futures::future::join_all(tasks).await
}

pub async fn fetch_source(http: &Http, src: &Source) -> Result<Vec<Item>> {
    if src.kind == SourceKind::Schedule {
        let now = Timestamp::now();
        let mut items = Vec::new();
        for day in schedule::dates(now) {
            let url = format!(
                "{}{}dates={day}",
                src.url,
                if src.url.contains('?') { '&' } else { '?' }
            );
            let json = http.get_text(&url).await?;
            items.extend(schedule::parse(src, &json, now)?);
        }
        items.truncate(src.max_items);
        return Ok(items);
    }
    if src.kind == SourceKind::Results {
        return fetch_results(http, src).await;
    }
    let body = http.get_text(&src.url).await?;
    match src.kind {
        SourceKind::Schedule | SourceKind::Results => unreachable!("handled above"),
        SourceKind::Rss => listing::parse_feed(src, &body),
        SourceKind::Html => listing::parse_listing(src, &src.url, &body),
    }
}

/// Finished games of the scoreboard (US days "now − 8 h" and the one before): one summary request per game.
/// A game whose summary fails is skipped (the next run tries again); a failing scoreboard fails the source.
async fn fetch_results(http: &Http, src: &Source) -> Result<Vec<Item>> {
    let now = Timestamp::now();
    let mut ids = Vec::new();
    for day in schedule::result_dates(now) {
        let url = format!(
            "{}{}dates={day}",
            src.url,
            if src.url.contains('?') { '&' } else { '?' }
        );
        for id in schedule::finished_ids(&http.get_text(&url).await?, now)? {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    let mut items = Vec::new();
    for id in ids.into_iter().take(src.max_items) {
        match http.get_text(&schedule::summary_url(&src.url, &id)).await {
            Ok(json) => match schedule::parse_result(src, &json, now) {
                Ok(Some(item)) => items.push(item),
                Ok(None) => {}
                Err(e) => eprintln!("[warn] game {id}: {e:#}"),
            },
            Err(e) => eprintln!("[warn] game {id}: {e:#}"),
        }
    }
    Ok(items)
}

/// Downloads an article page and extracts its body; videos get their title and channel from YouTube's
/// oEmbed (best effort: a failure leaves them empty). Posts on X are not looked up: its robots.txt
/// disallows `/oembed`, so they keep what the article page says (the linking paragraph).
pub async fn fetch_body(http: &Http, item: &Item) -> Result<Extracted> {
    let html = http.get_text(&item.url).await?;
    let mut ex = extract::extract(&html, item.body_selector.as_deref())?;
    for m in ex
        .media
        .iter_mut()
        .filter(|m| m.kind == extract::MediaKind::YouTube)
    {
        let url = format!(
            "https://www.youtube.com/oembed?format=json&url={}",
            url::form_urlencoded::byte_serialize(m.url.as_bytes()).collect::<String>()
        );
        match http
            .get_text(&url)
            .await
            .and_then(|t| Ok(serde_json::from_str::<serde_json::Value>(&t)?))
        {
            Ok(v) => {
                let field = |k: &str| {
                    v[k].as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                };
                m.title = field("title");
                m.author = field("author_name");
            }
            Err(e) => tracing::debug!(url = %m.url, error = %e, "no YouTube oEmbed"),
        }
    }
    Ok(ex)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Scraping;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn feed_then_body_end_to_end() {
        let server = MockServer::start().await;
        let feed = include_str!("../../tests/fixtures/fetcher/feed.rss.xml")
            .replace("https://news.example", &server.uri());
        let routes = [
            (
                "/robots.txt",
                "User-agent: *\nDisallow: /private/\n".to_string(),
            ),
            ("/feed.xml", feed),
            (
                "/nba/2026/12/07/gulls-foxes.html",
                include_str!("../../tests/fixtures/fetcher/article_selector.html").into(),
            ),
        ];
        for (p, body) in routes {
            Mock::given(method("GET"))
                .and(path(p))
                .respond_with(ResponseTemplate::new(200).set_body_string(body))
                .mount(&server)
                .await;
        }
        let http = Http::new(&Scraping {
            user_agent: "TestBot/1.0".into(),
            delay_between_requests_ms: 0,
            respect_robots_txt: true,
        })
        .unwrap();
        let src = Source {
            name: "Fixture".into(),
            active: true,
            kind: SourceKind::Rss,
            language: "en".into(),
            url: format!("{}/feed.xml", server.uri()),
            link_selector: None,
            body_selector: Some("div.article-body p".into()),
            url_contains: None,
            reader_time: None,
            max_items: 30,
        };
        let items = fetch_source(&http, &src).await.unwrap();
        assert_eq!(items.len(), 3);
        let body = fetch_body(&http, &items[0]).await.unwrap();
        assert_eq!(body.method, extract::Method::Selector);
        assert!(body.text.contains("Sam Okafor led all scorers"));
        // Not mocked → 404 is reported per item, not a panic.
        assert!(fetch_body(&http, &items[1]).await.is_err());
    }
}
