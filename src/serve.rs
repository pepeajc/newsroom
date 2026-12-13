//! `serve`: local dashboard (ADR 021). A tiny HTTP server on 127.0.0.1 that shows whether the daily
//! timer is active, when it runs, what the pipeline does and how the last run went, and can install /
//! enable / disable the timer or start a run. No new dependencies: requests are small and one at a time.
//!
//! Security model: loopback only; the `Host` header must be this server (DNS rebinding); every POST needs
//! a matching `Origin` and a per-process random token that only the served page contains (cross-site
//! requests cannot read it); the actions are a fixed list that takes no arguments.

use crate::config::{Area, Config, ModelSpec};
use crate::db::Db;
use crate::sysd::{self, Action};
use crate::{llm, pipeline};
use anyhow::{Context, Result};
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const INDEX_HTML: &str = include_str!("web/index.html");
const MAX_HEAD: usize = 16 * 1024;
const MAX_BODY: usize = 4 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// What each pipeline stage does, in run order (shown in the dashboard).
const STAGES: [(&str, &str); 7] = [
    (
        "fetch",
        "Download the listings of the active sources, store new articles and group the same story across sources.",
    ),
    (
        "evaluate",
        "Prefilter by age and keywords; the editor model scores and routes each story; the best are approved up to the daily cap.",
    ),
    (
        "facts",
        "Download the approved articles and build a fact sheet where every fact carries literal evidence, plus knowledge-base facts.",
    ),
    (
        "write",
        "The routed writers draft in the area's output language using only the fact sheet.",
    ),
    (
        "verify",
        "Deterministic checks plus a sentence-level verifier; one rewrite on failure; the draft ends verified or needs_review.",
    ),
    (
        "publish",
        "Copy verified drafts to output/<area>/<date>/ready/ and write INDEX.md.",
    ),
    (
        "rosters",
        "Weekly: compare the KB team cards with public roster pages (report only, never edits cards).",
    ),
];

#[derive(Serialize)]
struct StageView {
    name: &'static str,
    what: &'static str,
    /// Model(s) used by the stage, if any.
    models: Vec<String>,
}

#[derive(Serialize)]
struct DayReady {
    day: String,
    files: Vec<ReadyFile>,
}

#[derive(Serialize)]
struct ReadyFile {
    name: String,
    title: String,
}

#[derive(Serialize)]
struct AreaView {
    id: String,
    name: String,
    max_stories_per_day: usize,
    stages: Vec<StageView>,
    articles: Vec<(String, usize)>,
    drafts: Vec<(String, usize)>,
    ready: Vec<DayReady>,
    roster_configured: bool,
    roster_last_report: Option<String>,
    roster_due: bool,
}

#[derive(Serialize)]
struct StatusView {
    now: String,
    systemd: sysd::Status,
    ollama_up: bool,
    areas: Vec<AreaView>,
    log_tail: Vec<String>,
}

pub async fn run(cfg: &Config, port: u16) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .await
        .with_context(|| format!("cannot listen on 127.0.0.1:{port}"))?;
    let token = random_token()?;
    println!("Dashboard: http://127.0.0.1:{port}   (Ctrl-C to stop)");
    loop {
        let (mut sock, _) = listener.accept().await?;
        match tokio::time::timeout(REQUEST_TIMEOUT, handle(cfg, &mut sock, port, &token)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::warn!("request failed: {e:#}"),
            Err(_) => tracing::warn!("request timed out"),
        }
        let _ = sock.shutdown().await;
    }
}

fn random_token() -> Result<String> {
    use std::io::Read;
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[derive(Debug)]
struct Request {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    /// Bytes of the request head including the blank line.
    head_len: usize,
}

/// Parses the request line and headers; `None` until the head is complete or if it is malformed.
fn parse_request(buf: &[u8]) -> Option<Request> {
    let end = buf.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let head = std::str::from_utf8(&buf[..end]).ok()?;
    let mut lines = head.split("\r\n");
    let mut parts = lines.next()?.split(' ');
    let (method, path) = (parts.next()?.to_string(), parts.next()?.to_string());
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    Some(Request {
        method,
        path,
        headers,
        head_len: end,
    })
}

/// Checks Host (always) and Origin + token (POST). `Err` carries the HTTP status.
fn authorize(req: &Request, port: u16, token: &str) -> Result<(), u16> {
    let hosts = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if !req.headers.get("host").is_some_and(|h| hosts.contains(h)) {
        return Err(403);
    }
    match req.method.as_str() {
        "GET" => Ok(()),
        "POST" => {
            let origin_ok = req
                .headers
                .get("origin")
                .is_some_and(|o| hosts.iter().any(|h| o == &format!("http://{h}")));
            let token_ok = req
                .headers
                .get("x-newsroom-token")
                .is_some_and(|t| t == token);
            if origin_ok && token_ok {
                Ok(())
            } else {
                Err(403)
            }
        }
        _ => Err(405),
    }
}

struct Response {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
}

impl Response {
    fn json<T: Serialize>(status: u16, value: &T) -> Self {
        Self {
            status,
            content_type: "application/json",
            body: serde_json::to_vec(value).unwrap_or_default(),
        }
    }

    fn text(status: u16, msg: &str) -> Self {
        Self {
            status,
            content_type: "text/plain; charset=utf-8",
            body: msg.as_bytes().to_vec(),
        }
    }
}

async fn handle(cfg: &Config, sock: &mut TcpStream, port: u16, token: &str) -> Result<()> {
    let mut buf = Vec::new();
    let req = loop {
        if let Some(req) = parse_request(&buf) {
            break req;
        }
        if buf.len() > MAX_HEAD {
            return respond(sock, Response::text(431, "request too large")).await;
        }
        let mut chunk = [0u8; 2048];
        let n = sock.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    if let Err(status) = authorize(&req, port, token) {
        return respond(sock, Response::text(status, "forbidden")).await;
    }
    let mut body = buf[req.head_len..].to_vec();
    let wanted: usize = req
        .headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if wanted > MAX_BODY {
        return respond(sock, Response::text(413, "body too large")).await;
    }
    while body.len() < wanted {
        let mut chunk = [0u8; 1024];
        let n = sock.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    let response = route(cfg, &req, &body, token).await;
    respond(sock, response).await
}

async fn route(cfg: &Config, req: &Request, body: &[u8], token: &str) -> Response {
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") => Response {
            status: 200,
            content_type: "text/html; charset=utf-8",
            body: INDEX_HTML.replace("__TOKEN__", token).into_bytes(),
        },
        ("GET", "/api/status") => Response::json(200, &status_view(cfg).await),
        ("POST", "/api/action") => {
            #[derive(serde::Deserialize)]
            struct Body {
                action: String,
            }
            let Some(action) = serde_json::from_slice::<Body>(body)
                .ok()
                .and_then(|b| Action::parse(&b.action))
            else {
                return Response::text(400, "unknown action");
            };
            match sysd::apply(action, &cfg.root) {
                Ok(message) => {
                    Response::json(200, &serde_json::json!({ "ok": true, "message": message }))
                }
                Err(e) => Response::json(
                    200,
                    &serde_json::json!({ "ok": false, "message": format!("{e:#}") }),
                ),
            }
        }
        _ => Response::text(404, "not found"),
    }
}

async fn respond(sock: &mut TcpStream, r: Response) -> Result<()> {
    let reason = match r.status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n\
         Content-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'\r\n\
         Connection: close\r\n\r\n",
        r.status,
        r.content_type,
        r.body.len()
    );
    sock.write_all(head.as_bytes()).await?;
    sock.write_all(&r.body).await?;
    Ok(())
}

async fn status_view(cfg: &Config) -> StatusView {
    let ollama_up = match llm::Llm::new(&cfg.global) {
        Ok(llm) => tokio::time::timeout(Duration::from_secs(3), llm.ping())
            .await
            .unwrap_or(false),
        Err(_) => false,
    };
    let db_path = cfg.root.join(crate::DB_PATH);
    let db = db_path.exists().then(|| Db::open(&db_path).ok()).flatten();
    let today = jiff::ZonedDateTime::now().date();
    let areas = cfg
        .areas
        .iter()
        .filter(|a| a.settings.active)
        .map(|a| area_view(cfg, a, db.as_ref(), today))
        .collect();
    StatusView {
        now: jiff::ZonedDateTime::now()
            .strftime("%Y-%m-%d %H:%M:%S %Z")
            .to_string(),
        systemd: sysd::status(),
        ollama_up,
        areas,
        log_tail: sysd::log_tail(40),
    }
}

fn area_view(cfg: &Config, area: &Area, db: Option<&Db>, today: jiff::civil::Date) -> AreaView {
    let id = area.id();
    let m = &cfg.global.models;
    let writer_models: Vec<String> = {
        let mut v: Vec<String> = area.writers.iter().map(|w| model_label(&w.model)).collect();
        v.sort();
        v.dedup();
        v
    };
    let roster_configured = area.settings.kb.roster_check.is_some();
    let last = pipeline::last_roster_report(&cfg.root, id);
    let stages = STAGES
        .iter()
        .filter(|(name, _)| *name != "rosters" || roster_configured)
        .map(|&(name, what)| StageView {
            name,
            what,
            models: match name {
                "evaluate" => vec![model_label(&m.editor)],
                "facts" => vec![model_label(&m.facts)],
                "write" => writer_models.clone(),
                "verify" => vec![model_label(&m.verifier)],
                _ => Vec::new(),
            },
        })
        .collect();
    AreaView {
        id: id.to_string(),
        name: area.settings.name.clone(),
        max_stories_per_day: area.settings.general.max_stories_per_day,
        stages,
        articles: db.and_then(|d| d.state_counts(id).ok()).unwrap_or_default(),
        drafts: db.and_then(|d| d.draft_counts(id).ok()).unwrap_or_default(),
        ready: ready_days(&cfg.root, id, 3),
        roster_configured,
        roster_last_report: last.map(|d| d.to_string()),
        roster_due: roster_configured && pipeline::roster_check_due(last, today),
    }
}

fn model_label(m: &ModelSpec) -> String {
    if m.is_cloud() {
        format!("cloud: {}", m.model_id())
    } else {
        m.model_id().to_string()
    }
}

/// The newest `days` folders of `output/<area>/` that have a `ready/` folder, with the draft titles.
fn ready_days(root: &Path, area: &str, days: usize) -> Vec<DayReady> {
    let Ok(entries) = std::fs::read_dir(root.join("output").join(area)) else {
        return Vec::new();
    };
    let mut dirs: Vec<_> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    dirs.sort_by(|a, b| b.cmp(a));
    dirs.into_iter()
        .filter(|d| d.join("ready").is_dir())
        .take(days)
        .map(|d| {
            let mut files: Vec<ReadyFile> = std::fs::read_dir(d.join("ready"))
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .filter(|e| e.file_name().to_string_lossy().ends_with(".md"))
                .map(|e| ReadyFile {
                    name: e.file_name().to_string_lossy().into_owned(),
                    title: front_matter_title(&e.path()),
                })
                .collect();
            files.sort_by(|a, b| a.name.cmp(&b.name));
            DayReady {
                day: d
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                files,
            }
        })
        .collect()
}

fn front_matter_title(path: &Path) -> String {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| {
            t.lines()
                .find_map(|l| l.strip_prefix("title:"))
                .map(|v| v.trim().trim_matches('"').to_string())
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(method: &str, headers: &[(&str, &str)]) -> Request {
        Request {
            method: method.into(),
            path: "/".into(),
            headers: headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            head_len: 0,
        }
    }

    #[test]
    fn request_head_is_parsed_once_complete() {
        assert!(parse_request(b"GET / HTTP/1.1\r\nHost: x").is_none());
        let raw =
            b"POST /api/action HTTP/1.1\r\nHost: localhost:8787\r\nContent-Length: 3\r\n\r\nabc";
        let r = parse_request(raw).unwrap();
        assert_eq!(
            (r.method.as_str(), r.path.as_str()),
            ("POST", "/api/action")
        );
        assert_eq!(r.headers["content-length"], "3");
        assert_eq!(r.head_len, raw.len() - 3);
    }

    #[test]
    fn host_header_must_be_this_server() {
        let ok = req("GET", &[("host", "127.0.0.1:8787")]);
        assert_eq!(authorize(&ok, 8787, "t"), Ok(()));
        let rebinding = req("GET", &[("host", "evil.example:8787")]);
        assert_eq!(authorize(&rebinding, 8787, "t"), Err(403));
        assert_eq!(authorize(&req("GET", &[]), 8787, "t"), Err(403));
    }

    #[test]
    fn posts_need_origin_and_token() {
        let h = ("host", "localhost:8787");
        let good = req(
            "POST",
            &[
                h,
                ("origin", "http://localhost:8787"),
                ("x-newsroom-token", "t"),
            ],
        );
        assert_eq!(authorize(&good, 8787, "t"), Ok(()));
        let no_token = req("POST", &[h, ("origin", "http://localhost:8787")]);
        assert_eq!(authorize(&no_token, 8787, "t"), Err(403));
        let wrong_token = req(
            "POST",
            &[
                h,
                ("origin", "http://localhost:8787"),
                ("x-newsroom-token", "x"),
            ],
        );
        assert_eq!(authorize(&wrong_token, 8787, "t"), Err(403));
        let cross_site = req(
            "POST",
            &[
                h,
                ("origin", "https://evil.example"),
                ("x-newsroom-token", "t"),
            ],
        );
        assert_eq!(authorize(&cross_site, 8787, "t"), Err(403));
        let no_origin = req("POST", &[h, ("x-newsroom-token", "t")]);
        assert_eq!(authorize(&no_origin, 8787, "t"), Err(403));
        assert_eq!(authorize(&req("DELETE", &[h]), 8787, "t"), Err(405));
    }

    #[test]
    fn token_is_random_hex() {
        let (a, b) = (random_token().unwrap(), random_token().unwrap());
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn ready_days_lists_newest_folders_with_titles() {
        let root = tempfile::tempdir().unwrap();
        for (day, with_ready) in [
            ("2026-12-10", true),
            ("2026-12-11", false),
            ("2026-12-12", true),
        ] {
            let dir = root.path().join("output/nba").join(day);
            std::fs::create_dir_all(&dir).unwrap();
            if with_ready {
                std::fs::create_dir_all(dir.join("ready")).unwrap();
                std::fs::write(
                    dir.join("ready/1-x--recap.md"),
                    "---\ntitle: \"Headline\"\n---\n\nbody\n",
                )
                .unwrap();
            }
        }
        let days = ready_days(root.path(), "nba", 3);
        let names: Vec<&str> = days.iter().map(|d| d.day.as_str()).collect();
        assert_eq!(names, ["2026-12-12", "2026-12-10"]);
        assert_eq!(days[0].files[0].title, "Headline");
        assert!(ready_days(root.path(), "other", 3).is_empty());
    }
}
