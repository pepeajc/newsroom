//! Polite HTTP client: fixed User-Agent, per-host rate limit and robots.txt.
//!
//! Every request to a host (robots.txt included) waits until at least
//! `delay_between_requests_ms` have passed since the previous one to that host.
//! Requests to different hosts run in parallel.

use crate::config::Scraping;
use anyhow::{Context, Result, anyhow, bail};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use texting_robots::Robot;
use tokio::sync::OnceCell;
use tokio::time::Instant;
use url::Url;

const TIMEOUT: Duration = Duration::from_secs(20);

/// robots.txt verdict for one origin. `None` = no restrictions (missing robots.txt).
type RobotsCell = Arc<OnceCell<Option<Arc<Robot>>>>;

pub struct Http {
    client: reqwest::Client,
    user_agent: String,
    delay: Duration,
    respect_robots: bool,
    /// host -> earliest instant the next request may start
    next_slot: Mutex<HashMap<String, Instant>>,
    /// origin -> parsed robots.txt (fetched once, shared by concurrent tasks)
    robots: Mutex<HashMap<String, RobotsCell>>,
}

impl Http {
    pub fn new(s: &Scraping) -> Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent(&s.user_agent)
            .timeout(TIMEOUT)
            .build()
            .context("cannot build HTTP client")?;
        Ok(Http {
            client,
            user_agent: s.user_agent.clone(),
            delay: Duration::from_millis(s.delay_between_requests_ms),
            respect_robots: s.respect_robots_txt,
            next_slot: Mutex::new(HashMap::new()),
            robots: Mutex::new(HashMap::new()),
        })
    }

    /// GET `url` as text, after checking robots.txt and waiting for the host's slot.
    pub async fn get_text(&self, url: &str) -> Result<String> {
        let parsed = Url::parse(url).with_context(|| format!("invalid URL '{url}'"))?;
        if self.respect_robots && !self.allowed(&parsed).await? {
            bail!("robots.txt disallows {url}");
        }
        let resp = self.send(&parsed).await?;
        let status = resp.status();
        if !status.is_success() {
            bail!("HTTP {status} for {url}");
        }
        resp.text()
            .await
            .with_context(|| format!("cannot read body of {url}"))
    }

    async fn send(&self, url: &Url) -> Result<reqwest::Response> {
        self.wait_turn(url.host_str().unwrap_or_default()).await;
        tracing::debug!(%url, "GET");
        self.client
            .get(url.clone())
            .send()
            .await
            .with_context(|| format!("request failed: {url}"))
    }

    /// Reserves the next slot for `host` and sleeps until it starts.
    async fn wait_turn(&self, host: &str) {
        let start = {
            let mut slots = self.next_slot.lock().expect("lock poisoned");
            let now = Instant::now();
            let start = slots.get(host).copied().map_or(now, |t| t.max(now));
            slots.insert(host.to_string(), start + self.delay);
            start
        };
        tokio::time::sleep_until(start).await;
    }

    async fn allowed(&self, url: &Url) -> Result<bool> {
        let origin = url.origin().ascii_serialization();
        let cell = self
            .robots
            .lock()
            .expect("lock poisoned")
            .entry(origin.clone())
            .or_default()
            .clone();
        let robot = cell.get_or_try_init(|| self.load_robots(&origin)).await?;
        Ok(robot.as_ref().is_none_or(|r| r.allowed(url.as_str())))
    }

    /// 4xx → no restrictions; 5xx or network error → fail (don't crawl blind).
    async fn load_robots(&self, origin: &str) -> Result<Option<Arc<Robot>>> {
        let url = Url::parse(&format!("{origin}/robots.txt"))?;
        let resp = self.send(&url).await?;
        let status = resp.status();
        if status.is_client_error() {
            tracing::debug!(%url, %status, "no robots.txt, allowing all");
            return Ok(None);
        }
        if !status.is_success() {
            bail!("HTTP {status} for {url}; not crawling {origin}");
        }
        let body = resp.bytes().await?;
        let robot =
            Robot::new(&self.user_agent, &body).map_err(|e| anyhow!("cannot parse {url}: {e}"))?;
        Ok(Some(Arc::new(robot)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    pub fn scraping(delay_ms: u64) -> Scraping {
        Scraping {
            user_agent: "TestBot/1.0".into(),
            delay_between_requests_ms: delay_ms,
            respect_robots_txt: true,
        }
    }

    async fn server_with_robots(robots: ResponseTemplate) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/robots.txt"))
            .respond_with(robots)
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/ok"))
            .respond_with(ResponseTemplate::new(200).set_body_string("hello"))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/private/page"))
            .respond_with(ResponseTemplate::new(200).set_body_string("secret"))
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn respects_robots_and_fetches_it_once() {
        let robots = "User-agent: *\nDisallow: /private/\n\nUser-agent: OtherBot\nDisallow: /\n";
        let server = server_with_robots(ResponseTemplate::new(200).set_body_string(robots)).await;
        let http = Http::new(&scraping(0)).unwrap();
        assert_eq!(
            http.get_text(&format!("{}/ok", server.uri()))
                .await
                .unwrap(),
            "hello"
        );
        assert_eq!(
            http.get_text(&format!("{}/ok", server.uri()))
                .await
                .unwrap(),
            "hello"
        );
        let err = http
            .get_text(&format!("{}/private/page", server.uri()))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("robots.txt disallows"));
        // `expect(1)` on /robots.txt is checked when the server drops.
    }

    #[tokio::test]
    async fn missing_robots_allows_everything() {
        let server = server_with_robots(ResponseTemplate::new(404)).await;
        let http = Http::new(&scraping(0)).unwrap();
        let body = http
            .get_text(&format!("{}/private/page", server.uri()))
            .await
            .unwrap();
        assert_eq!(body, "secret");
    }

    #[tokio::test]
    async fn robots_server_error_blocks_crawling() {
        let server = server_with_robots(ResponseTemplate::new(503)).await;
        let http = Http::new(&scraping(0)).unwrap();
        assert!(
            http.get_text(&format!("{}/ok", server.uri()))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn http_errors_are_reported() {
        let server = server_with_robots(ResponseTemplate::new(404)).await;
        let http = Http::new(&scraping(0)).unwrap();
        let err = http
            .get_text(&format!("{}/missing", server.uri()))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("HTTP 404"), "{err}");
    }

    #[tokio::test]
    async fn same_host_requests_are_spaced() {
        let server = server_with_robots(ResponseTemplate::new(404)).await;
        let http = Http::new(&scraping(150)).unwrap();
        let url = format!("{}/ok", server.uri());
        let start = std::time::Instant::now();
        // robots + 3 pages = 4 requests → at least 3 gaps, even when run concurrently.
        let (a, b, c) = tokio::join!(
            http.get_text(&url),
            http.get_text(&url),
            http.get_text(&url)
        );
        a.unwrap();
        b.unwrap();
        c.unwrap();
        assert!(
            start.elapsed() >= Duration::from_millis(450),
            "{:?}",
            start.elapsed()
        );
    }
}
