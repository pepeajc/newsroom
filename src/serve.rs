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
use crate::{llm, pipeline, writer};
use anyhow::{Context, Result};
use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const INDEX_HTML: &str = include_str!("web/index.html");
const MAX_HEAD: usize = 16 * 1024;
const MAX_BODY: usize = 4 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// What each pipeline stage does, in run order (shown in the dashboard).
const STAGES: [(&str, &str); 8] = [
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
        "videos",
        "Uploads of the official YouTube channels matched to the stories by KB entities (needs YOUTUBE_API_KEY).",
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
pub(crate) struct StorySource {
    pub(crate) name: String,
    pub(crate) url: String,
}

#[derive(Serialize)]
struct FactSheetFact {
    id: String,
    kind: String,
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    evidence: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct MediaView {
    pub(crate) kind: String,
    pub(crate) url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    caption: Option<String>,
}

#[derive(Serialize)]
struct DraftView {
    story_id: i64,
    writer_id: String,
    title: String,
    file_path: String,
    verification: String,
    attempts: u32,
    event_date: Option<String>,
    words: usize,
    sources: Vec<StorySource>,
    body: String,
    report: Option<String>,
    /// Why it waits for a human; empty unless `needs_review`.
    review_reasons: Vec<String>,
    fact_sheet: Vec<FactSheetFact>,
    media: Vec<MediaView>,
}

#[derive(Serialize)]
struct RunView {
    date: String,
    area: String,
    ready: usize,
    needs_review: usize,
    pending: usize,
}

#[derive(Serialize)]
struct StatusView {
    now: String,
    systemd: sysd::Status,
    ollama_up: bool,
    binary: BinaryView,
    areas: Vec<AreaView>,
    log_tail: Vec<String>,
}

/// Whether the timers' binary (`target/release/newsroom`) is older than the code: a commit without
/// `cargo build --release` leaves the morning run on old code, silently.
#[derive(Serialize, PartialEq, Debug)]
struct BinaryView {
    exists: bool,
    built: Option<String>,
    /// The newest source file changed after the build, if any.
    newer: Option<String>,
}

/// Prompts and config are read at run time; only what is compiled in counts.
const COMPILED: &[&str] = &["src", "Cargo.toml", "Cargo.lock"];

fn binary_view(root: &Path) -> BinaryView {
    let built = fs::metadata(root.join("target/release/newsroom")).and_then(|m| m.modified());
    let Ok(built) = built else {
        return BinaryView {
            exists: false,
            built: None,
            newer: None,
        };
    };
    let mut newest: Option<(std::time::SystemTime, PathBuf)> = None;
    let mut stack: Vec<PathBuf> = COMPILED.iter().map(|p| root.join(p)).collect();
    while let Some(p) = stack.pop() {
        let Ok(meta) = fs::metadata(&p) else { continue };
        if meta.is_dir() {
            if let Ok(rd) = fs::read_dir(&p) {
                stack.extend(rd.flatten().map(|e| e.path()));
            }
        } else if let Ok(m) = meta.modified()
            && newest.as_ref().is_none_or(|(t, _)| m > *t)
        {
            newest = Some((m, p));
        }
    }
    let stamp = |t: std::time::SystemTime| {
        jiff::Timestamp::try_from(t)
            .map(|ts| {
                ts.to_zoned_datetime(jiff::tz::TimeZone::system())
                    .strftime("%Y-%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_default()
    };
    BinaryView {
        exists: true,
        built: Some(stamp(built)),
        newer: newest
            .filter(|(t, _)| *t > built)
            .map(|(_, p)| p.strip_prefix(root).unwrap_or(&p).display().to_string()),
    }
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
        ("GET", path)
            if path.starts_with("/api/drafts")
                && !path.contains("/approve")
                && !path.contains("/save") =>
        {
            let Some(area) = path
                .strip_prefix("/api/drafts/")
                .and_then(|s| s.split(['/', '?']).next())
                .filter(|s| !s.is_empty())
            else {
                return Response::text(400, "missing area");
            };
            let status_filter = url_param(path, "status");
            Response::json(200, &drafts_view(cfg, area, status_filter.as_deref()).await)
        }
        ("POST", path) if path.contains("/approve") => {
            let parts: Vec<&str> = path.split('/').collect();
            if parts.len() >= 5 && parts[1] == "api" && parts[2] == "drafts" {
                let story_id = parts[3].parse::<i64>();
                let writer_id = parts.get(4).map(|s| s.to_string());
                if let (Ok(sid), Some(wid)) = (story_id, writer_id) {
                    return approve_draft(cfg, sid, &wid).await;
                }
            }
            Response::text(400, "invalid path")
        }
        ("POST", path) if path.contains("/reject") || path.contains("/restore") => {
            let Some((sid, wid)) = draft_path_ids(path) else {
                return Response::text(400, "invalid path");
            };
            if path.ends_with("/reject") {
                reject_draft(cfg, sid, &wid).await
            } else {
                restore_draft(cfg, sid, &wid).await
            }
        }
        ("POST", path) if path.contains("/save") => {
            let parts: Vec<&str> = path.split('/').collect();
            if parts.len() >= 5 && parts[1] == "api" && parts[2] == "drafts" {
                let story_id = parts[3].parse::<i64>();
                let writer_id = parts.get(4).map(|s| s.to_string());
                if let (Ok(sid), Some(wid)) = (story_id, writer_id) {
                    #[derive(serde::Deserialize)]
                    struct SaveBody {
                        body: String,
                    }
                    match serde_json::from_slice::<SaveBody>(body) {
                        Ok(save_body) => return save_draft(cfg, sid, &wid, &save_body.body).await,
                        Err(_) => return Response::text(400, "invalid JSON body"),
                    }
                }
            }
            Response::text(400, "invalid path")
        }
        ("GET", path) if path.starts_with("/api/digest/") => {
            let Some(area) = path
                .strip_prefix("/api/digest/")
                .and_then(|s| s.split('?').next())
                .filter(|s| !s.is_empty())
            else {
                return Response::text(400, "missing area");
            };
            digest_preview(
                cfg,
                area,
                url_param(path, "day").as_deref(),
                url_param(path, "digest").as_deref(),
            )
        }
        ("GET", path) if path.starts_with("/api/export/") => {
            let Some(area) = path
                .strip_prefix("/api/export/")
                .and_then(|s| s.split('?').next())
                .filter(|s| !s.is_empty())
            else {
                return Response::text(400, "missing area");
            };
            export_json(cfg, area, url_param(path, "day").as_deref())
        }
        ("GET", path) if path.starts_with("/api/delivery/") => {
            let area = path
                .strip_prefix("/api/delivery/")
                .and_then(|s| s.split('?').next())
                .unwrap_or_default();
            delivery_view(cfg, area)
        }
        ("POST", "/api/deliver") => {
            #[derive(serde::Deserialize)]
            struct DeliverBody {
                area: String,
                #[serde(default)]
                force: bool,
                #[serde(default)]
                digest: Option<String>,
            }
            match serde_json::from_slice::<DeliverBody>(body) {
                Ok(req) => deliver_now(cfg, &req.area, req.force, req.digest).await,
                Err(_) => Response::text(400, "invalid JSON body"),
            }
        }
        ("POST", "/api/publish") => {
            #[derive(serde::Deserialize)]
            struct PublishBody {
                area: String,
            }
            match serde_json::from_slice::<PublishBody>(body) {
                Ok(req) => {
                    let db_path = cfg.root.join(crate::DB_PATH);
                    let Some(db) = db_path.exists().then(|| Db::open(&db_path).ok()).flatten()
                    else {
                        return Response::text(500, "database not found");
                    };
                    match crate::output::publish(&cfg.root, &db, &req.area) {
                        Ok(published) => Response::json(
                            200,
                            &serde_json::json!({
                                "ok": true,
                                "message": format!("Published: {} ready, {} needs review, {} pending",
                                    published.ready, published.needs_review, published.pending),
                                "data": published
                            }),
                        ),
                        Err(e) => Response::json(
                            200,
                            &serde_json::json!({
                                "ok": false,
                                "message": format!("Publish failed: {:#}", e)
                            }),
                        ),
                    }
                }
                Err(_) => Response::text(400, "invalid JSON body"),
            }
        }
        ("GET", "/api/runs") => Response::json(200, &runs_view(cfg).await),
        ("GET", path) if path.starts_with("/api/kanban") => {
            let Some(area) = path
                .strip_prefix("/api/kanban/")
                .map(|s| s.split('?').next().unwrap_or(s))
                .filter(|s| !s.is_empty())
            else {
                return Response::text(400, "missing area");
            };
            Response::json(200, &kanban_view(cfg, area).await)
        }
        ("GET", "/api/progress") => {
            if let Some(progress) = crate::progress::read_progress() {
                Response::json(200, &progress)
            } else {
                Response::json(200, &serde_json::json!({ "running": false }))
            }
        }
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

fn url_param(path: &str, key: &str) -> Option<String> {
    path.split('?').nth(1).and_then(|qs| {
        qs.split('&').find_map(|pair| {
            let (k, v) = pair.split_once('=')?;
            if k == key { Some(v.to_string()) } else { None }
        })
    })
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
         Content-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src https: data:; frame-src https://www.youtube.com; connect-src 'self'\r\n\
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
        binary: binary_view(&cfg.root),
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

/// Parses the YAML front matter of a draft into a simple key-value map.
pub(crate) fn parse_front_matter(text: &str) -> HashMap<String, String> {
    let (front, _) = writer::split_front_matter(text);
    let mut map = HashMap::new();
    let mut current_key = String::new();
    let mut current_val = String::new();

    for line in front.lines() {
        // Detectar si la línea tiene indentación
        let indent = line.len() - line.trim_start().len();
        let trimmed = line.trim();

        // Línea de nivel superior (sin indentación) que contiene ':'
        if indent == 0 && trimmed.contains(':') {
            // Guardar el valor anterior si existe
            if !current_key.is_empty() {
                map.insert(current_key.clone(), current_val.trim().to_string());
            }
            // Extraer nueva clave-valor
            if let Some((key, val)) = trimmed.split_once(':') {
                current_key = key.trim().to_string();
                current_val = val.trim().trim_matches('"').to_string();
            }
        } else if indent > 0 && !current_key.is_empty() {
            // Línea indentada - parte de una estructura anidada
            current_val.push('\n');
            current_val.push_str(trimmed);
        }
    }

    // Guardar el último valor
    if !current_key.is_empty() {
        map.insert(current_key, current_val.trim().to_string());
    }

    map
}

/// Parses sources from front matter value: "- name: X\n  url: Y\n- name: Z\n  url: W".
pub(crate) fn parse_sources(fm_value: &str) -> Vec<StorySource> {
    let mut sources = Vec::new();
    let mut current_name = String::new();
    let mut current_url = String::new();
    for line in fm_value.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix("- name:") {
            if !current_name.is_empty() && !current_url.is_empty() {
                sources.push(StorySource {
                    name: current_name.clone(),
                    url: current_url.clone(),
                });
            }
            current_name = name.trim().trim_matches('"').to_string();
            current_url = String::new();
        } else if let Some(url) = line.strip_prefix("url:") {
            current_url = url.trim().trim_matches('"').to_string();
        }
    }
    if !current_name.is_empty() && !current_url.is_empty() {
        sources.push(StorySource {
            name: current_name,
            url: current_url,
        });
    }
    sources
}

/// Parses media from front matter value: "- kind: image\n  url: X\n- kind: youtube\n  url: Y".
pub(crate) fn parse_media(fm_value: &str) -> Vec<MediaView> {
    let mut media = Vec::new();
    let mut current_kind = String::new();
    let mut current_url = String::new();
    let mut current_caption: Option<String> = None;
    for line in fm_value.lines() {
        let line = line.trim();
        if let Some(kind) = line.strip_prefix("- kind:") {
            if !current_kind.is_empty() && !current_url.is_empty() {
                media.push(MediaView {
                    kind: current_kind.clone(),
                    url: current_url.clone(),
                    caption: current_caption.clone(),
                });
            }
            current_kind = kind.trim().trim_matches('"').to_string();
            current_url = String::new();
            current_caption = None;
        } else if let Some(url) = line.strip_prefix("url:") {
            current_url = url.trim().trim_matches('"').to_string();
        } else if let Some(caption) = line.strip_prefix("caption:") {
            current_caption = Some(caption.trim().trim_matches('"').to_string());
        }
    }
    if !current_kind.is_empty() && !current_url.is_empty() {
        media.push(MediaView {
            kind: current_kind,
            url: current_url,
            caption: current_caption,
        });
    }
    media
}

/// Lists all drafts for an area with their full content, fact sheet and verification report.
async fn drafts_view(cfg: &Config, area: &str, status_filter: Option<&str>) -> Vec<DraftView> {
    let db_path = cfg.root.join(crate::DB_PATH);
    let Some(db) = db_path.exists().then(|| Db::open(&db_path).ok()).flatten() else {
        return Vec::new();
    };
    let pending_only = status_filter == Some("pending");
    let Ok(rows) = db.drafts_of_area(area, pending_only) else {
        return Vec::new();
    };
    let mut drafts = Vec::new();
    for row in rows {
        if let Some(filter) = status_filter
            && row.verification != filter
        {
            continue;
        }
        let full_path = cfg.root.join(&row.file_path);
        let Ok(content) = std::fs::read_to_string(&full_path) else {
            continue;
        };
        let fm = parse_front_matter(&content);
        let (_, body) = writer::split_front_matter(&content);
        let report_path = full_path.with_extension("report.md");
        let report = std::fs::read_to_string(&report_path).ok();
        let fact_sheet = parse_fact_sheet(&row.sheet);
        let sources = fm
            .get("sources")
            .map(|s| parse_sources(s))
            .unwrap_or_default();
        let media = fm.get("media").map(|s| parse_media(s)).unwrap_or_default();
        let words = fm.get("words").and_then(|s| s.parse().ok()).unwrap_or(0);
        let review_reasons = match cfg.area(area).and_then(|a| a.writer(&row.writer_id)) {
            Ok(w) if row.verification == "needs_review" => {
                let stored = row.report.as_deref();
                let parsed = stored.and_then(|r| serde_json::from_str(r).ok());
                crate::verifier::review_reasons(parsed.as_ref(), w.publish_range(), words)
            }
            _ => vec![],
        };
        drafts.push(DraftView {
            story_id: row.story_id,
            writer_id: row.writer_id.clone(),
            title: fm.get("title").cloned().unwrap_or_default(),
            file_path: row.file_path.clone(),
            verification: row.verification.clone(),
            attempts: fm.get("attempts").and_then(|s| s.parse().ok()).unwrap_or(1),
            event_date: fm.get("event_date").cloned(),
            words,
            sources,
            body: body.to_string(),
            report,
            review_reasons,
            fact_sheet,
            media,
        });
    }
    drafts
}

/// Parses the fact sheet JSON into a list of facts for display.
fn parse_fact_sheet(sheet_json: &str) -> Vec<FactSheetFact> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(sheet_json) else {
        return Vec::new();
    };
    value
        .get("facts")
        .and_then(|f| f.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|f| {
                    Some(FactSheetFact {
                        id: f.get("id")?.as_str()?.to_string(),
                        kind: f.get("kind")?.as_str()?.to_string(),
                        text: f.get("text")?.as_str()?.to_string(),
                        evidence: f.get("evidence").and_then(|e| e.as_str()).map(String::from),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Looks up a draft and its area in the DB (the area comes from the story, ADR 027).
fn find_draft<'a>(
    cfg: &'a Config,
    story_id: i64,
    writer_id: &str,
) -> std::result::Result<(Db, &'a Area, crate::db::DraftRow), Response> {
    let db_path = cfg.root.join(crate::DB_PATH);
    let Some(db) = db_path.exists().then(|| Db::open(&db_path).ok()).flatten() else {
        return Err(Response::text(500, "database not found"));
    };
    let (area_id, row) = match db.draft(story_id, writer_id) {
        Ok(Some(found)) => found,
        Ok(None) => return Err(Response::text(404, "draft not found")),
        Err(_) => return Err(Response::text(500, "cannot read drafts")),
    };
    let Ok(area) = cfg.area(&area_id) else {
        return Err(Response::text(500, "draft belongs to an unknown area"));
    };
    Ok((db, area, row))
}

/// Appends a section to the draft's `<draft>.report.md` (created if missing).
fn append_report(draft: &Path, section: &str) -> std::io::Result<()> {
    let path = draft.with_extension("report.md");
    let mut md = std::fs::read_to_string(&path).unwrap_or_default();
    if !md.is_empty() && !md.ends_with('\n') {
        md.push('\n');
    }
    md.push_str(section);
    std::fs::write(path, md)
}

/// Manual approval (ADR 027) of a `verified` or `needs_review` draft: status `approved_manual` in the DB and
/// the front matter (attempts and the stored verification report are kept), a note in the report, and a copy
/// in `ready/` (`publish` keeps it there).
async fn approve_draft(cfg: &Config, story_id: i64, writer_id: &str) -> Response {
    let (db, _, row) = match find_draft(cfg, story_id, writer_id) {
        Ok(found) => found,
        Err(resp) => return resp,
    };
    if row.verification != "verified" && row.verification != "needs_review" {
        return Response::text(400, "only verified or needs_review drafts can be approved");
    }
    let src = cfg.root.join(&row.file_path);
    let Ok(text) = std::fs::read_to_string(&src) else {
        return Response::text(500, "cannot read draft file");
    };
    let (_, body) = writer::split_front_matter(&text);
    let (title, body) = writer::split_draft(body);
    let text = writer::patch_draft(&text, &title.unwrap_or_default(), &body, "approved_manual");
    if let Err(e) = std::fs::write(&src, &text) {
        return Response::text(500, &format!("cannot write draft: {e}"));
    }
    let note = format!(
        "\n## Manual approval\n\nApproved from the dashboard (status was `{}`).\n",
        row.verification
    );
    if let Err(e) = append_report(&src, &note) {
        tracing::warn!("could not note the manual approval in the report: {e:#}");
    }
    let Some(day_dir) = src.parent() else {
        return Response::text(500, "invalid draft path");
    };
    let ready_dir = day_dir.join("ready");
    if let Err(e) = std::fs::create_dir_all(&ready_dir) {
        return Response::text(500, &format!("cannot create ready/: {e}"));
    }
    let file_name = src.file_name().unwrap_or_default();
    if let Err(e) = std::fs::copy(&src, ready_dir.join(file_name)) {
        return Response::text(500, &format!("cannot copy to ready/: {e}"));
    }
    if let Err(e) = db.set_verification(story_id, writer_id, "approved_manual") {
        return Response::text(500, &format!("cannot store the approval: {e:#}"));
    }
    Response::json(
        200,
        &serde_json::json!({ "ok": true, "message": "draft approved manually" }),
    )
}

/// Story and writer ids of `/api/drafts/<story_id>/<writer_id>/<action>`.
fn draft_path_ids(path: &str) -> Option<(i64, String)> {
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() >= 5 && parts[1] == "api" && parts[2] == "drafts" {
        return Some((parts[3].parse().ok()?, parts[4].to_string()));
    }
    None
}

/// Human rejection: the draft leaves the queue and `ready/` (publish drops the copy) and is never re-verified
/// by `verify --all`. Allowed from `needs_review`, `verified` and `approved_manual` (retracting a publication).
async fn reject_draft(cfg: &Config, story_id: i64, writer_id: &str) -> Response {
    let (db, area, row) = match find_draft(cfg, story_id, writer_id) {
        Ok(found) => found,
        Err(resp) => return resp,
    };
    if !matches!(
        row.verification.as_str(),
        "needs_review" | "verified" | "approved_manual"
    ) {
        return Response::text(
            400,
            "only needs_review, verified or approved_manual drafts can be rejected",
        );
    }
    change_status(
        cfg,
        &db,
        area.id(),
        &row,
        "rejected",
        &format!(
            "\n## Manual rejection\n\nRejected from the dashboard (status was `{}`).\n",
            row.verification
        ),
        "draft rejected",
    )
}

/// Puts a rejected draft back in the review queue (`needs_review`).
async fn restore_draft(cfg: &Config, story_id: i64, writer_id: &str) -> Response {
    let (db, area, row) = match find_draft(cfg, story_id, writer_id) {
        Ok(found) => found,
        Err(resp) => return resp,
    };
    if row.verification != "rejected" {
        return Response::text(400, "only rejected drafts can be restored");
    }
    change_status(
        cfg,
        &db,
        area.id(),
        &row,
        "needs_review",
        "\n## Restored\n\nRestored to review from the dashboard.\n",
        "draft restored to review",
    )
}

/// Shared tail of reject/restore: front matter, report note, DB status and a publish sync of `ready/`.
fn change_status(
    cfg: &Config,
    db: &Db,
    area: &str,
    row: &crate::db::DraftRow,
    new_status: &str,
    note: &str,
    message: &str,
) -> Response {
    let src = cfg.root.join(&row.file_path);
    let Ok(text) = std::fs::read_to_string(&src) else {
        return Response::text(500, "cannot read draft file");
    };
    let (_, body) = writer::split_front_matter(&text);
    let (title, body) = writer::split_draft(body);
    let text = writer::patch_draft(&text, &title.unwrap_or_default(), &body, new_status);
    if let Err(e) = std::fs::write(&src, &text) {
        return Response::text(500, &format!("cannot write draft: {e}"));
    }
    if let Err(e) = append_report(&src, note) {
        tracing::warn!("could not note the status change in the report: {e:#}");
    }
    if let Err(e) = db.set_verification(row.story_id, &row.writer_id, new_status) {
        return Response::text(500, &format!("cannot store the status: {e:#}"));
    }
    if let Err(e) = crate::output::publish(&cfg.root, db, area) {
        tracing::warn!("publish sync after status change failed: {e:#}");
    }
    Response::json(200, &serde_json::json!({ "ok": true, "message": message }))
}

/// Saves a human edit of a `needs_review` draft (`# title` + body, as shown in the editor). The draft stays
/// `needs_review`: Verification A (deterministic) runs again on the new text, `words` is recomputed and the
/// result is appended to the report, so the reviewer sees what is still unsupported before approving.
async fn save_draft(cfg: &Config, story_id: i64, writer_id: &str, new_body: &str) -> Response {
    let (_, area, row) = match find_draft(cfg, story_id, writer_id) {
        Ok(found) => found,
        Err(resp) => return resp,
    };
    if row.verification != "needs_review" {
        return Response::text(400, "only needs_review drafts can be edited");
    }
    let Ok(sheet) = serde_json::from_str::<crate::facts::FactSheet>(&row.sheet) else {
        return Response::text(500, "stored fact sheet is not valid JSON");
    };
    let full_path = cfg.root.join(&row.file_path);
    let Ok(content) = std::fs::read_to_string(&full_path) else {
        return Response::text(500, "cannot read draft file");
    };
    let (title, body) = writer::split_draft(&new_body.replace("\r\n", "\n"));
    let title = title.unwrap_or_else(|| {
        let (_, old) = writer::split_front_matter(&content);
        writer::split_draft(old).0.unwrap_or_default()
    });
    let new_content = writer::patch_draft(&content, &title, &body, "needs_review");
    if let Err(e) = std::fs::write(&full_path, &new_content) {
        return Response::text(500, &format!("cannot write draft: {e}"));
    }
    let (_, checked) = writer::split_front_matter(&new_content);
    let issues = crate::verifier::check_draft(
        checked,
        &sheet,
        &area.glossary,
        &crate::verifier::kb_vocabulary(cfg, area),
        crate::verifier::Switches::from_config(cfg),
    );
    let mut section = format!(
        "\n## Manual edit\n\nEdited from the dashboard ({} words). Verification A after the edit: {} issue(s).\n",
        writer::word_count(&body),
        issues.len()
    );
    for i in &issues {
        section.push_str(&format!("- {:?}: {} — {}\n", i.check, i.item, i.detail));
    }
    if let Err(e) = append_report(&full_path, &section) {
        tracing::warn!("could not note the edit in the report: {e:#}");
    }
    let message = if issues.is_empty() {
        "draft saved; Verification A finds no issue".to_string()
    } else {
        format!(
            "draft saved; Verification A finds {} issue(s), see the report",
            issues.len()
        )
    };
    Response::json(200, &serde_json::json!({ "ok": true, "message": message }))
}

/// Today's output day folder name (`YYYY-MM-DD`) or a validated `?day=`.
fn digest_day(day: Option<&str>) -> Option<String> {
    match day {
        Some(d) if d.len() == 10 && d.chars().all(|c| c.is_ascii_digit() || c == '-') => {
            Some(d.to_string())
        }
        Some(_) => None,
        None => Some(jiff::ZonedDateTime::now().date().to_string()),
    }
}

/// The digest as it would be emailed (HTML), nothing written or sent. The page shows it in a new tab.
/// `digest` picks one of `[[delivery.digests]]` (default: the first).
fn digest_preview(cfg: &Config, area: &str, day: Option<&str>, digest: Option<&str>) -> Response {
    let Some(day) = digest_day(day) else {
        return Response::text(400, "invalid day");
    };
    let db_path = cfg.root.join(crate::DB_PATH);
    let Some(db) = db_path.exists().then(|| Db::open(&db_path).ok()).flatten() else {
        return Response::text(500, "database not found");
    };
    let Ok(area) = cfg.area(area) else {
        return Response::text(404, "unknown area");
    };
    let specs = crate::deliver::digests_of(&cfg.global.delivery, area);
    let spec = match digest {
        None => specs[0],
        Some(id) => match specs.iter().find(|s| s.is_some_and(|s| s.id == id)) {
            Some(s) => *s,
            None => return Response::text(404, "unknown digest"),
        },
    };
    // What the next send would carry; if everything went out already, show the whole day instead.
    let preview = crate::deliver::to_send_of(cfg, area, &db, &day, false, spec).and_then(
        |(items, _, update)| {
            if items.is_empty() {
                crate::deliver::to_send_of(cfg, area, &db, &day, true, spec)
                    .map(|(all, _, _)| (all, false))
            } else {
                Ok((items, update))
            }
        },
    );
    match preview {
        Ok((items, _)) if items.is_empty() => Response::text(404, "no ready drafts for that day"),
        Ok((items, update)) => Response {
            status: 200,
            content_type: "text/html; charset=utf-8",
            body: crate::deliver::render(&cfg.global.delivery, area, &day, items, update, spec)
                .html
                .into_bytes(),
        },
        Err(e) => Response::text(500, &format!("cannot build the digest: {e:#}")),
    }
}

/// The day's publishable drafts as JSON for another app (independent of the email). Never sends or records anything.
fn export_json(cfg: &Config, area: &str, day: Option<&str>) -> Response {
    let Some(day) = digest_day(day) else {
        return Response::text(400, "invalid day");
    };
    let db_path = cfg.root.join(crate::DB_PATH);
    let Some(db) = db_path.exists().then(|| Db::open(&db_path).ok()).flatten() else {
        return Response::text(500, "database not found");
    };
    let Ok(area) = cfg.area(area) else {
        return Response::text(404, "unknown area");
    };
    match crate::deliver::export_json(cfg, area, &db, &day) {
        Ok(v) => Response::json(200, &v),
        Err(e) => Response::text(500, &format!("cannot build the export: {e:#}")),
    }
}

/// Delivery configuration and state for the newest output day, for the dashboard.
fn delivery_view(cfg: &Config, area: &str) -> Response {
    let d = &cfg.global.delivery;
    let day = digest_day(None).unwrap_or_default();
    let db_path = cfg.root.join(crate::DB_PATH);
    let db = db_path.exists().then(|| Db::open(&db_path).ok()).flatten();
    let sent = db
        .as_ref()
        .and_then(|db| db.delivery(area, &day).ok().flatten());
    // Drafts that became publishable after the last send (0 when nothing was sent yet: everything is new).
    let pending = db
        .as_ref()
        .zip(cfg.area(area).ok())
        .and_then(|(db, a)| crate::deliver::to_send(cfg, a, db, &day, false).ok())
        .map_or(0, |(items, _, _)| items.len());
    // One row per digest (ADR 028 amendment): what is ready, what went out, what the next send carries.
    let digests: Vec<serde_json::Value> = db
        .as_ref()
        .zip(cfg.area(area).ok())
        .map(|(db, a)| {
            crate::deliver::digests_of(d, a)
                .into_iter()
                .filter_map(|spec| {
                    let (items, total, _) =
                        crate::deliver::to_send_of(cfg, a, db, &day, false, spec).ok()?;
                    Some(serde_json::json!({
                        "id": spec.map(|s| s.id.as_str()),
                        "title": spec.map_or("Digest", |s| s.title.as_str()),
                        "not_before": spec.and_then(|s| s.not_before.as_deref()),
                        "total": total,
                        "pending": items.len(),
                        "delivered": total - items.len(),
                    }))
                })
                .collect()
        })
        .unwrap_or_default();
    Response::json(
        200,
        &serde_json::json!({
            "enabled": d.enabled,
            "transport": d.transport,
            "recipients": d.to.len(),
            "day": day,
            "sent": sent,
            "pending": pending,
            "digests": digests,
        }),
    )
}

/// "Send digest now" (ADR 028): same code as the `deliver` command for today's folder.
async fn deliver_now(cfg: &Config, area: &str, force: bool, digest: Option<String>) -> Response {
    let db_path = cfg.root.join(crate::DB_PATH);
    let Some(db) = db_path.exists().then(|| Db::open(&db_path).ok()).flatten() else {
        return Response::text(500, "database not found");
    };
    let Ok(area) = cfg.area(area) else {
        return Response::text(404, "unknown area");
    };
    let day = digest_day(None).unwrap_or_default();
    let opts = crate::deliver::Options {
        dry_run: false,
        force,
        digest,
    };
    match crate::deliver::deliver(cfg, &db, area, &day, opts).await {
        Ok(out) => Response::json(
            200,
            &serde_json::json!({ "ok": out.sent, "message": out.message, "data": out }),
        ),
        Err(e) => Response::json(
            200,
            &serde_json::json!({ "ok": false, "message": format!("Delivery failed: {e:#}") }),
        ),
    }
}

/// Parses recent systemd journal entries to build a run history.
async fn runs_view(_cfg: &Config) -> Vec<RunView> {
    let output = std::process::Command::new("journalctl")
        .args([
            "--user",
            "-u",
            "newsroom.service",
            "--no-pager",
            "-n",
            "200",
        ])
        .output()
        .ok();
    let Some(output) = output else {
        return Vec::new();
    };
    let log = String::from_utf8_lossy(&output.stdout);
    let mut runs = Vec::new();
    let mut current_date = String::new();
    let mut current_area = String::new();
    let mut ready = 0;
    let mut needs_review = 0;
    let mut pending = 0;
    for line in log.lines() {
        if line.contains("Pipeline complete") {
            if !current_date.is_empty() && !current_area.is_empty() {
                runs.push(RunView {
                    date: current_date.clone(),
                    area: current_area.clone(),
                    ready,
                    needs_review,
                    pending,
                });
            }
            current_date = String::new();
            current_area = String::new();
            ready = 0;
            needs_review = 0;
            pending = 0;
        } else if line.contains("area=") {
            if let Some(area) = line
                .split("area=")
                .nth(1)
                .and_then(|s| s.split_whitespace().next())
            {
                current_area = area.to_string();
            }
        } else if line.contains("ready=") {
            if let Some(r) = line
                .split("ready=")
                .nth(1)
                .and_then(|s| s.split_whitespace().next())
            {
                ready = r.parse().unwrap_or(0);
            }
        } else if line.contains("needs_review=") {
            if let Some(n) = line
                .split("needs_review=")
                .nth(1)
                .and_then(|s| s.split_whitespace().next())
            {
                needs_review = n.parse().unwrap_or(0);
            }
        } else if line.contains("pending=") {
            if let Some(p) = line
                .split("pending=")
                .nth(1)
                .and_then(|s| s.split_whitespace().next())
            {
                pending = p.parse().unwrap_or(0);
            }
        } else if let Some(date) = extract_date_from_log(line) {
            current_date = date;
        }
    }
    if !current_date.is_empty() && !current_area.is_empty() {
        runs.push(RunView {
            date: current_date,
            area: current_area,
            ready,
            needs_review,
            pending,
        });
    }
    runs.reverse();
    runs
}

/// Returns all stories with their complete information for the kanban view.
async fn kanban_view(cfg: &Config, area: &str) -> Vec<crate::db::KanbanStory> {
    let db_path = cfg.root.join(crate::DB_PATH);
    let Some(db) = db_path.exists().then(|| Db::open(&db_path).ok()).flatten() else {
        return Vec::new();
    };
    db.kanban_stories(area).unwrap_or_default()
}

fn extract_date_from_log(line: &str) -> Option<String> {
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() >= 3 {
        Some(format!("{} {}", parts[0], parts[1]))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_binary_is_out_of_date_when_a_compiled_file_is_newer() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        fs::create_dir_all(root.join("src/fetcher")).unwrap();
        fs::create_dir_all(root.join("target/release")).unwrap();
        fs::create_dir_all(root.join("system_prompts")).unwrap();
        assert!(!binary_view(&root).exists);
        let at = |rel: &str, secs: u64| {
            let f = fs::File::create(root.join(rel)).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(secs))
                .unwrap();
        };
        at("src/main.rs", 1_000);
        at("src/fetcher/http.rs", 2_000);
        at("target/release/newsroom", 3_000);
        at("system_prompts/verifier.md", 9_000); // read at run time: does not count
        let v = binary_view(&root);
        assert!(v.exists && v.newer.is_none() && v.built.is_some(), "{v:?}");
        at("src/fetcher/http.rs", 4_000);
        assert_eq!(
            binary_view(&root).newer.as_deref(),
            Some("src/fetcher/http.rs")
        );
    }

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
    fn draft_action_paths_are_parsed() {
        assert_eq!(
            draft_path_ids("/api/drafts/12/recap/reject"),
            Some((12, "recap".to_string()))
        );
        assert_eq!(draft_path_ids("/api/drafts/x/recap/reject"), None);
        assert_eq!(draft_path_ids("/api/other/1/recap/reject"), None);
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
