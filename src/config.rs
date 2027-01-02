//! Loading and validation of `config/` (global settings + one folder per area).
//!
//! Layout and semantics: docs/PLAN.md §4. Every struct uses `deny_unknown_fields`
//! so typos in TOML keys fail loudly instead of being silently ignored.

// Many fields are consumed by later phases (fetcher, editor, kb, verifier).
// TODO: remove this allow once Phase 8 is done.
#![allow(dead_code)]

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Prefix in skill paths that points to the shared `config/skills/` folder.
pub const COMMON_PREFIX: &str = "@common/";
/// Category that means "do not write"; it must never be routed.
pub const DISCARD: &str = "discard";

// ---------------------------------------------------------------- global.toml

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlobalConfig {
    pub models: Models,
    pub ollama: OllamaSettings,
    /// Optional remote backend (ADR 020). Absent = fully local.
    #[serde(default)]
    pub cloud: Option<CloudSettings>,
    pub scraping: Scraping,
    pub kb: KbSettings,
    pub verification: Verification,
    /// Daily email digest (ADR 028). Absent = disabled.
    #[serde(default)]
    pub delivery: DeliverySettings,
}

/// `[delivery]` in `global.toml` (ADR 028). Secrets (API key) come from the environment, never from here.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DeliverySettings {
    pub enabled: bool,
    /// `resend` (HTTPS API) or `file` (digest written to disk only).
    pub transport: String,
    pub from: String,
    pub to: Vec<String>,
    pub api_url: String,
    pub api_key_env: String,
    pub subject_prefix: String,
    /// Section titles in display order (writers declare theirs with `section`); the rest follow alphabetically.
    pub section_order: Vec<String>,
    pub intro: String,
    pub footer: String,
    /// Added to the subject of a second digest of the same day that carries only late items.
    pub update_label: String,
    /// Hotlink the article's lead image in the email.
    pub images: bool,
    /// One email per content type (ADR 028 amendment): each digest carries the export `piece_types` it lists and
    /// is not sent before its `not_before` local time. Empty = one digest with everything (the original behaviour).
    pub digests: Vec<DigestSpec>,
}

/// `[[delivery.digests]]`: one email of the day for some piece types (ADR 028 amendment).
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DigestSpec {
    /// Short id: CLI `deliver --digest <id>`, file names (`digest-<id>.html`), dashboard.
    pub id: String,
    /// Shown in the subject and heading, e.g. "Crónicas".
    pub title: String,
    /// Export piece types it carries (`[export] piece_types` of the areas).
    pub piece_types: Vec<String>,
    /// Local time `HH:MM` before which a scheduled send of today's digest waits (e.g. previews in the afternoon).
    #[serde(default)]
    pub not_before: Option<String>,
}

impl DigestSpec {
    /// `not_before` as a civil time, if set and valid.
    pub fn not_before_time(&self) -> Option<jiff::civil::Time> {
        self.not_before.as_deref().and_then(|t| t.parse().ok())
    }
}

impl Default for DeliverySettings {
    fn default() -> Self {
        Self {
            enabled: false,
            transport: "resend".into(),
            from: String::new(),
            to: Vec::new(),
            api_url: "https://api.resend.com/emails".into(),
            api_key_env: "RESEND_API_KEY".into(),
            subject_prefix: "Newsroom".into(),
            section_order: Vec::new(),
            intro: String::new(),
            footer: String::new(),
            update_label: "update".into(),
            images: false,
            digests: Vec::new(),
        }
    }
}

/// Where a role's model runs: a bare string is a local Ollama model, `{ cloud = "@cf/..." }` is a
/// remote one (ADR 020).
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum ModelSpec {
    Local(String),
    Cloud(CloudModel),
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CloudModel {
    pub cloud: String,
}

impl ModelSpec {
    pub fn cloud(id: impl Into<String>) -> Self {
        Self::Cloud(CloudModel { cloud: id.into() })
    }

    /// Model id as the backend knows it (Ollama name or provider id).
    pub fn model_id(&self) -> &str {
        match self {
            Self::Local(name) => name,
            Self::Cloud(m) => &m.cloud,
        }
    }

    pub fn is_cloud(&self) -> bool {
        matches!(self, Self::Cloud(_))
    }
}

impl std::fmt::Display for ModelSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Local(name) => write!(f, "{name}"),
            Self::Cloud(m) => write!(f, "cloud:{}", m.cloud),
        }
    }
}

impl std::str::FromStr for ModelSpec {
    type Err = std::convert::Infallible;

    /// CLI form: `cloud:<id>` for a remote model, anything else is a local Ollama name.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s.strip_prefix("cloud:") {
            Some(id) => Self::cloud(id),
            None => Self::Local(s.to_string()),
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloudSettings {
    /// `{account_id}` is replaced at runtime (Cloudflare Workers AI layout).
    pub base_url: String,
    pub account_id_env: String,
    pub api_key_env: String,
    /// Sent as `reasoning_effort`. Reasoning models otherwise burn `max_tokens` before answering.
    #[serde(default)]
    pub reasoning_effort: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Models {
    pub editor: ModelSpec,
    pub facts: ModelSpec,
    pub verifier: ModelSpec,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OllamaSettings {
    pub url: String,
    pub num_ctx: u32,
    pub keep_alive: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scraping {
    pub user_agent: String,
    pub delay_between_requests_ms: u64,
    pub respect_robots_txt: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KbSettings {
    pub max_cards_per_story: usize,
    pub max_k_chars: usize,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verification {
    pub writer_retries: u32,
    pub check_numbers: bool,
    pub check_quotes: bool,
    pub check_proper_nouns: bool,
    pub max_unsupported_claims: u32,
}

// ---------------------------------------------------------------- area.toml

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AreaSettings {
    pub id: String,
    pub name: String,
    pub active: bool,
    pub output_language: String,
    pub general: AreaGeneral,
    pub prefilter: Prefilter,
    pub classification: Classification,
    /// category -> writers allowed to cover it
    pub routing: BTreeMap<String, Vec<String>>,
    pub selection: Selection,
    /// KB tools for this area (optional).
    #[serde(default)]
    pub kb: AreaKb,
    /// Piece typing for the JSON export (optional).
    #[serde(default)]
    pub export: ExportSettings,
    /// Videos from official YouTube channels matched to stories (optional, ADR 033).
    #[serde(default)]
    pub youtube: Option<YouTubeSettings>,
}

/// `[youtube]`: official channels whose uploads are matched to stories by KB entities (ADR 033). Read with the
/// YouTube Data API (`YOUTUBE_API_KEY` in `env.local`); without the key the stage is skipped.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct YouTubeSettings {
    /// Channel ids (`UC` + 22 characters); their uploads playlist is read every run (1 quota unit each).
    pub channels: Vec<String>,
    /// Country of the readers (ISO 3166-1 alpha-2, e.g. "ES"): videos YouTube does not play there are never used.
    pub region: String,
    /// Words in a video title that win a tie between equally good matches, in any case (e.g. "highlights").
    #[serde(default)]
    pub prefer_titles: Vec<String>,
    /// Videos published from `window_days` before a story's draft day to the day after it can match it.
    #[serde(default = "default_video_window")]
    pub window_days: u32,
    /// Videos attached to one story at most.
    #[serde(default = "default_videos_per_story")]
    pub max_per_story: usize,
    /// Data API searches per run (100 quota units each) for stories of `search_piece_types` that still have
    /// no tweet or video after the uploads were matched; 0 = never search.
    #[serde(default)]
    pub search_budget: usize,
    #[serde(default)]
    pub search_piece_types: Vec<String>,
}

fn default_video_window() -> u32 {
    2
}

fn default_videos_per_story() -> usize {
    1
}

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct AreaKb {
    pub roster_check: Option<RosterCheck>,
}

/// `kb check-rosters` (ADR 009, ADR 012): read the names listed on each team card's `roster_url`
/// and compare them with the cards. Compare-only: nothing is copied into cards.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RosterCheck {
    /// Hosts a `roster_url` may point to. Adding one requires reading its terms first (ADR 009).
    pub allowed_hosts: Vec<String>,
    /// CSS selector of the element whose text is the page's JSON data (e.g. `script#__NEXT_DATA__`).
    pub json_selector: String,
    pub lists: Vec<RosterList>,
}

/// One list of people on the page and the relation that should link them to the team.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RosterList {
    /// Relation kind from `kb/relations.toml` (subject = person, object = team).
    pub relation: String,
    /// JSON Pointer (RFC 6901) to the array of entries.
    pub pointer: String,
    /// Field of each entry holding the person's name.
    pub name_field: String,
    /// Keep only entries whose field equals one of the values (e.g. coach types).
    #[serde(default)]
    pub filter: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AreaGeneral {
    pub relevance_threshold: u8,
    pub max_stories_per_day: usize,
    pub editor_batch_size: usize,
    pub max_age_hours: u32,
    /// Categories with their own daily cap that is added to `max_stories_per_day` (ADR 030):
    /// e.g. `{ previews = 3 }` = up to 3 of those on top of the general cap. They do not use general slots.
    #[serde(default)]
    pub extra_daily_quota: BTreeMap<String, usize>,
    /// Per-category relevance threshold that replaces `relevance_threshold` for that category (ADR 030 amendment):
    /// e.g. `{ previews = 5 }`, because a routine game preview rarely scores 7 yet has its own quota.
    #[serde(default)]
    pub category_threshold: BTreeMap<String, u8>,
    /// `run` first takes only the stories of this source kind from evaluate to publish, then does a full pass with a
    /// new fetch (ADR 034): `results` = the night's game chronicles are ready before anything else is written.
    #[serde(default)]
    pub first_pass: Option<SourceKind>,
    /// Ask the editor model whether a story about to be approved repeats an approved one (ADR 037).
    #[serde(default)]
    pub same_event_check: bool,
    /// Stories from a source of this kind always pass, with this category and writers (ADR 036): the source already
    /// says what the item is, so the editor's score only ranks them inside the daily quota.
    #[serde(default)]
    pub always_pass: BTreeMap<SourceKind, AlwaysPass>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlwaysPass {
    pub category: String,
    pub writers: Vec<String>,
}

impl AreaGeneral {
    /// The relevance threshold that applies to `category`.
    pub fn threshold_for(&self, category: &str) -> u8 {
        self.category_threshold
            .get(category)
            .copied()
            .unwrap_or(self.relevance_threshold)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prefilter {
    #[serde(default)]
    pub include_words: Vec<String>,
    #[serde(default)]
    pub exclude_words: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Classification {
    pub categories: Vec<String>,
    /// One line per category for the editor prompt (optional, but strongly recommended).
    #[serde(default)]
    pub descriptions: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RumourPolicy {
    AttributedOnly,
    Reject,
    Allow,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    #[serde(default)]
    pub priority_topics: Vec<String>,
    #[serde(default)]
    pub ignore_topics: Vec<String>,
    pub rumours: RumourPolicy,
    #[serde(default)]
    pub editor_instructions: String,
}

// ---------------------------------------------------------------- sources.toml

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct SourcesFile {
    #[serde(default)]
    sources: Vec<Source>,
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Rss,
    Html,
    /// Scoreboard JSON (ESPN site API shape): one preview item per upcoming game (ADR 030).
    Schedule,
    /// Same scoreboard, finished games: one box-score item per game of the last 36 h (ADR 031).
    Results,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub name: String,
    pub active: bool,
    pub kind: SourceKind,
    pub language: String,
    pub url: String,
    pub link_selector: Option<String>,
    pub body_selector: Option<String>,
    /// Keep only items whose URL contains this substring (e.g. a site-wide feed filtered to `/nba/`).
    pub url_contains: Option<String>,
    /// `schedule` only: game times are written in the readers' time zone instead of the feed's (ADR 030 amendment).
    pub reader_time: Option<ReaderTime>,
    #[serde(default = "default_max_items")]
    pub max_items: usize,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReaderTime {
    /// IANA name, e.g. `Europe/Madrid`.
    pub timezone: String,
    /// How the item names that time, e.g. "Spanish peninsular time".
    pub label: String,
}

fn default_max_items() -> usize {
    30
}

// ---------------------------------------------------------------- glossary.toml

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Glossary {
    /// source term -> output-language term
    #[serde(default)]
    pub terms: BTreeMap<String, String>,
    #[serde(default)]
    pub allowed_vocabulary: AllowedVocabulary,
}

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct AllowedVocabulary {
    #[serde(default)]
    pub list: Vec<String>,
}

// ---------------------------------------------------------------- writers/profiles.toml

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WritersFile {
    writers: Vec<WriterProfile>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WriterProfile {
    pub id: String,
    pub name: String,
    pub model: ModelSpec,
    pub temperature: f32,
    /// Path relative to the area's `writers/` folder.
    pub persona: String,
    /// Paths relative to `writers/`, or `@common/<file>` for `config/skills/`.
    #[serde(default)]
    pub skills: Vec<String>,
    /// What the writer is asked for (and what triggers its one retry when short).
    pub word_range: [u32; 2],
    /// Fewest words a clean draft may have and still be published; default: `word_range[0]` (ADR 024 amendment).
    #[serde(default)]
    pub min_publish_words: Option<u32>,
    /// Title of the digest section this writer's drafts go in (ADR 028). Default "News".
    #[serde(default)]
    pub section: Option<String>,
    /// The writer only runs for stories that hold an article from a source of this kind (e.g. a preview
    /// writer needs a `schedule` item). Without one the pair is skipped at `write`, never guessed.
    #[serde(default)]
    pub requires_source: Option<SourceKind>,
}

impl WriterProfile {
    /// The length gate of `verify`: `min_publish_words` (or the range minimum) up to the range maximum.
    pub fn publish_range(&self) -> [u32; 2] {
        let [min, max] = self.word_range;
        [self.min_publish_words.unwrap_or(min), max]
    }
}

// ---------------------------------------------------------------- export (schema v2 typing)

/// How the JSON export types each piece for the consumer app (ADR 028 amendment, feed schema v2).
/// Order: writer override, then the category entry (if its `requires_source` is met), then `default`.
#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ExportSettings {
    /// Allowed `piece_type` values (the consumer's vocabulary). Empty = no typing in the export.
    #[serde(default)]
    pub piece_types: Vec<String>,
    pub default: Option<PieceRule>,
    /// Piece types the consumer accepts without a cover image (others are skipped and listed without one).
    #[serde(default)]
    pub image_optional: Vec<String>,
    /// piece_type -> embeds (posts on X plus YouTube videos) a piece needs to be exported; others are skipped and
    /// listed with the reason.
    #[serde(default)]
    pub embeds_min: BTreeMap<String, usize>,
    /// piece_type -> editor score from which `embeds_min` does not apply: the day's main news goes out even when
    /// nobody posted a usable embed.
    #[serde(default)]
    pub embeds_optional_from: BTreeMap<String, u8>,
    /// piece_type -> slug template for pieces about one game, e.g. "x-{home}-vs-{away}-{day}-{month}-{year}":
    /// `{home}`/`{away}` = last word of the team's name, the date is the game day. Without a game: title slug.
    #[serde(default)]
    pub slugs: BTreeMap<String, String>,
    /// Twelve month names for `{month}` in slug templates, in the output language.
    #[serde(default)]
    pub month_names: Vec<String>,
    /// Embed kind (`tweet`, `youtube`) -> title templates in the output language, tried in order: the first whose
    /// placeholders (`{author}`, `{title}`) are all known is used; the last has none, so a title always exists.
    #[serde(default)]
    pub embed_titles: BTreeMap<String, Vec<String>>,
    /// editor category -> piece
    #[serde(default)]
    pub categories: BTreeMap<String, PieceRule>,
    /// writer id -> piece (wins over the category)
    #[serde(default)]
    pub writers: BTreeMap<String, PieceRule>,
}

/// Names of the `{placeholders}` in a template, or why it is malformed.
pub fn placeholders(tpl: &str) -> std::result::Result<Vec<&str>, String> {
    let mut out = Vec::new();
    let mut rest = tpl;
    while let Some(i) = rest.find('{') {
        let Some(j) = rest[i..].find('}') else {
            return Err("unclosed '{'".into());
        };
        out.push(&rest[i + 1..i + j]);
        rest = &rest[i + j + 1..];
    }
    Ok(out)
}

/// What a draft is for the consumer: type, subtype and the source kind the matched rule required (the game it
/// is about comes from an article of that kind).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub piece_type: String,
    pub subtype: String,
    pub source: Option<SourceKind>,
}

#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PieceRule {
    pub piece_type: String,
    pub subtype: String,
    /// The rule applies only if the story holds an article from a source of this kind.
    #[serde(default)]
    pub requires_source: Option<SourceKind>,
    /// Subtype instead of `subtype` when the editor labelled the story a rumour (`attributed` / `unattributed`).
    #[serde(default)]
    pub rumour_subtype: Option<String>,
}

// ---------------------------------------------------------------- aggregate

#[derive(Debug)]
pub struct Area {
    pub dir: PathBuf,
    pub settings: AreaSettings,
    pub sources: Vec<Source>,
    pub glossary: Glossary,
    pub writers: Vec<WriterProfile>,
}

#[derive(Debug)]
pub struct Config {
    pub root: PathBuf,
    pub global: GlobalConfig,
    /// Every area found under `config/areas/` (folders starting with `_` are skipped).
    pub areas: Vec<Area>,
}

impl Config {
    /// Loads and validates the whole configuration rooted at `root` (the repo root).
    pub fn load(root: &Path) -> Result<Self> {
        let config_dir = root.join("config");
        let global: GlobalConfig = read_toml(&config_dir.join("global.toml"))?;

        let areas_dir = config_dir.join("areas");
        let mut dirs: Vec<PathBuf> = fs::read_dir(&areas_dir)
            .with_context(|| format!("cannot read {}", areas_dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .filter(|p| !dir_name(p).starts_with('_'))
            .collect();
        dirs.sort();

        let areas = dirs
            .iter()
            .map(|d| Area::load(d))
            .collect::<Result<Vec<_>>>()?;

        let config = Config {
            root: root.to_path_buf(),
            global,
            areas,
        };
        config.validate()?;
        Ok(config)
    }

    pub fn common_skills_dir(&self) -> PathBuf {
        self.root.join("config").join("skills")
    }

    pub fn area(&self, id: &str) -> Result<&Area> {
        match self.areas.iter().find(|a| a.settings.id == id) {
            Some(a) => Ok(a),
            None => bail!(
                "unknown area '{id}'. Available: {}",
                self.areas
                    .iter()
                    .map(|a| a.settings.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }

    /// Areas selected by an optional `--area` filter (default: all active areas).
    pub fn selected_areas(&self, filter: Option<&str>) -> Result<Vec<&Area>> {
        match filter {
            Some(id) => Ok(vec![self.area(id)?]),
            None => Ok(self.areas.iter().filter(|a| a.settings.active).collect()),
        }
    }

    fn validate(&self) -> Result<()> {
        let mut errors = Vec::new();
        let g = &self.global;
        if g.ollama.num_ctx < 2048 {
            errors.push(format!(
                "global: ollama.num_ctx = {} is too small (min 2048)",
                g.ollama.num_ctx
            ));
        }
        if !g.ollama.url.starts_with("http") {
            errors.push(format!(
                "global: ollama.url '{}' must be an http(s) URL",
                g.ollama.url
            ));
        }

        // ADR 028: an enabled digest needs a known transport, recipients and (for the API) a sender.
        let d = &g.delivery;
        if d.enabled {
            if !matches!(d.transport.as_str(), "resend" | "file") {
                errors.push(format!(
                    "global: delivery.transport '{}' must be 'resend' or 'file'",
                    d.transport
                ));
            }
            if d.to.is_empty() || d.to.iter().any(|a| !a.contains('@')) {
                errors.push("global: delivery.to must list email addresses when enabled".into());
            }
            if d.transport == "resend"
                && (d.from.trim().is_empty() || !d.api_url.starts_with("https://"))
            {
                errors.push(
                    "global: delivery.from and an https delivery.api_url are required for 'resend'"
                        .into(),
                );
            }
        }

        // ADR 028 amendment: digests have unique ids, valid times, and between them carry every piece type an active
        // area exports exactly once (a piece type no digest lists would never be emailed).
        let mut ids = HashSet::new();
        let mut listed: Vec<&str> = Vec::new();
        for spec in &d.digests {
            if spec.id.is_empty()
                || !spec
                    .id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
                || !ids.insert(spec.id.as_str())
            {
                errors.push(format!(
                    "global: delivery.digests id '{}' must be unique, lowercase [a-z0-9-]",
                    spec.id
                ));
            }
            if spec.piece_types.is_empty() {
                errors.push(format!(
                    "global: delivery.digests '{}' lists no piece_types",
                    spec.id
                ));
            }
            if spec.not_before.is_some() && spec.not_before_time().is_none() {
                errors.push(format!(
                    "global: delivery.digests '{}': not_before must be HH:MM",
                    spec.id
                ));
            }
            for t in &spec.piece_types {
                if listed.contains(&t.as_str()) {
                    errors.push(format!(
                        "global: delivery.digests: piece type '{t}' is listed by two digests"
                    ));
                }
                listed.push(t);
            }
        }
        if !d.digests.is_empty() {
            for area in self.areas.iter().filter(|a| a.settings.active) {
                for t in &area.settings.export.piece_types {
                    if !listed.contains(&t.as_str()) {
                        errors.push(format!(
                            "global: delivery.digests: no digest carries piece type '{t}' of area '{}'",
                            area.settings.id
                        ));
                    }
                }
            }
        }

        // ADR 020: a cloud model needs a [cloud] section, and that section needs a usable URL.
        let mut cloud_models: Vec<String> = Vec::new();
        let roles = [
            ("models.editor", &g.models.editor),
            ("models.facts", &g.models.facts),
            ("models.verifier", &g.models.verifier),
        ];
        for (label, spec) in roles {
            if spec.model_id().trim().is_empty() {
                errors.push(format!("global: {label} must not be empty"));
            }
            if spec.is_cloud() {
                cloud_models.push(format!("global: {label} = '{spec}'"));
            }
        }
        for area in &self.areas {
            for writer in &area.writers {
                if writer.model.model_id().trim().is_empty() {
                    errors.push(format!(
                        "area '{}': writer '{}' model must not be empty",
                        area.id(),
                        writer.id
                    ));
                }
                if writer.model.is_cloud() {
                    cloud_models.push(format!(
                        "area '{}': writer '{}' model = '{}'",
                        area.id(),
                        writer.id,
                        writer.model
                    ));
                }
            }
        }
        match &g.cloud {
            None => {
                for m in &cloud_models {
                    errors.push(format!("{m} needs a [cloud] section (ADR 020)"));
                }
            }
            Some(c) => {
                if !c.base_url.starts_with("https://") {
                    errors.push(format!(
                        "global: cloud.base_url '{}' must be an https URL",
                        c.base_url
                    ));
                }
                if !c.base_url.contains("{account_id}") {
                    errors.push(
                        "global: cloud.base_url must contain the '{account_id}' placeholder".into(),
                    );
                }
                for (field, value) in [
                    ("cloud.account_id_env", &c.account_id_env),
                    ("cloud.api_key_env", &c.api_key_env),
                ] {
                    if value.trim().is_empty() {
                        errors.push(format!("global: {field} must name an environment variable"));
                    }
                }
                if let Some(effort) = &c.reasoning_effort
                    && !matches!(effort.as_str(), "low" | "medium" | "high")
                {
                    errors.push(format!(
                        "global: cloud.reasoning_effort '{effort}' must be low, medium or high"
                    ));
                }
            }
        }
        let common = self.common_skills_dir();
        for area in &self.areas {
            errors.extend(area.validate(&common));
        }
        errors.extend(self.validate_roster_relations());
        if errors.is_empty() {
            Ok(())
        } else {
            bail!("invalid configuration:\n  - {}", errors.join("\n  - "))
        }
    }
}

impl Config {
    /// Cross-file rule: every `kb.roster_check` relation is a kind in `kb/relations.toml`.
    fn validate_roster_relations(&self) -> Vec<String> {
        let lists: Vec<(&str, &str)> = self
            .areas
            .iter()
            .filter_map(|a| a.settings.kb.roster_check.as_ref().map(|rc| (a.id(), rc)))
            .flat_map(|(id, rc)| rc.lists.iter().map(move |l| (id, l.relation.as_str())))
            .collect();
        if lists.is_empty() {
            return Vec::new();
        }
        let path = self.root.join("kb").join("relations.toml");
        let kinds: toml::Table = match read_toml(&path) {
            Ok(k) => k,
            Err(e) => return vec![format!("kb.roster_check needs {}: {e:#}", path.display())],
        };
        lists
            .into_iter()
            .filter(|(_, rel)| !kinds.contains_key(*rel))
            .map(|(id, rel)| {
                format!("area '{id}': kb.roster_check relation '{rel}' is not in kb/relations.toml")
            })
            .collect()
    }
}

impl Area {
    /// Loads one area folder. Does not validate; see [`Area::validate`].
    pub fn load(dir: &Path) -> Result<Self> {
        let settings: AreaSettings = read_toml(&dir.join("area.toml"))?;
        let sources_path = dir.join("sources.toml");
        let sources = if sources_path.exists() {
            read_toml::<SourcesFile>(&sources_path)?.sources
        } else {
            Vec::new()
        };
        let glossary_path = dir.join("glossary.toml");
        let glossary = if glossary_path.exists() {
            read_toml(&glossary_path)?
        } else {
            Glossary::default()
        };
        let writers = read_toml::<WritersFile>(&dir.join("writers").join("profiles.toml"))?.writers;
        Ok(Area {
            dir: dir.to_path_buf(),
            settings,
            sources,
            glossary,
            writers,
        })
    }

    pub fn id(&self) -> &str {
        &self.settings.id
    }

    pub fn writer(&self, id: &str) -> Result<&WriterProfile> {
        match self.writers.iter().find(|w| w.id == id) {
            Some(w) => Ok(w),
            None => bail!(
                "unknown writer '{id}' in area '{}'. Available: {}",
                self.id(),
                self.writers
                    .iter()
                    .map(|w| w.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }

    /// Resolves a persona/skill path declared in `profiles.toml`.
    pub fn resolve_asset(&self, rel: &str, common_skills_dir: &Path) -> PathBuf {
        match rel.strip_prefix(COMMON_PREFIX) {
            Some(rest) => common_skills_dir.join(rest),
            None => self.dir.join("writers").join(rel),
        }
    }

    /// Returns every problem found (empty = valid).
    pub fn validate(&self, common_skills_dir: &Path) -> Vec<String> {
        let s = &self.settings;
        let mut errors = Vec::new();
        let mut err = |msg: String| errors.push(format!("area '{}': {msg}", s.id));

        let folder = dir_name(&self.dir);
        if s.id != folder {
            err(format!("id must match its folder name '{folder}'"));
        }
        if !(1..=10).contains(&s.general.relevance_threshold) {
            err(format!(
                "general.relevance_threshold must be 1..=10, got {}",
                s.general.relevance_threshold
            ));
        }
        if s.general.editor_batch_size == 0 || s.general.max_stories_per_day == 0 {
            err("general.editor_batch_size and max_stories_per_day must be > 0".into());
        }

        // Categories and routing
        let cats = &s.classification.categories;
        let unique: HashSet<&str> = cats.iter().map(String::as_str).collect();
        if unique.len() != cats.len() {
            err("classification.categories contains duplicates".into());
        }
        if !unique.contains(DISCARD) {
            err(format!(
                "classification.categories must include '{DISCARD}'"
            ));
        }
        for (cat, n) in &s.general.category_threshold {
            if cat == DISCARD || !unique.contains(cat.as_str()) {
                err(format!(
                    "general.category_threshold: '{cat}' must be a routable category"
                ));
            }
            if !(1..=10).contains(n) {
                err(format!(
                    "general.category_threshold: '{cat}' must be 1..=10, got {n}"
                ));
            }
        }
        if let Some(k) = s.general.first_pass
            && !self.sources.iter().any(|x| x.active && x.kind == k)
        {
            err(format!(
                "general.first_pass: no active source has kind {k:?}"
            ));
        }
        for (kind, p) in &s.general.always_pass {
            if !self.sources.iter().any(|x| x.kind == *kind) {
                err(format!("general.always_pass: no source has kind {kind:?}"));
            }
            // Without its own quota a guaranteed pass could fill the general slots every day.
            if !s.general.extra_daily_quota.contains_key(&p.category) {
                err(format!(
                    "general.always_pass: category '{}' needs an extra_daily_quota",
                    p.category
                ));
            }
            let routed = s.routing.get(&p.category);
            if p.writers.is_empty()
                || !p
                    .writers
                    .iter()
                    .all(|w| routed.is_some_and(|r| r.contains(w)))
            {
                err(format!(
                    "general.always_pass: writers of {kind:?} must be routed for category '{}'",
                    p.category
                ));
            }
        }
        for (cat, n) in &s.general.extra_daily_quota {
            if cat == DISCARD || !unique.contains(cat.as_str()) {
                err(format!(
                    "general.extra_daily_quota: '{cat}' must be a routable category"
                ));
            }
            if *n == 0 {
                err(format!("general.extra_daily_quota: '{cat}' must be > 0"));
            }
        }
        for cat in s.classification.descriptions.keys() {
            if !unique.contains(cat.as_str()) {
                err(format!(
                    "classification.descriptions: '{cat}' is not in classification.categories"
                ));
            }
        }
        let writer_ids: HashSet<&str> = self.writers.iter().map(|w| w.id.as_str()).collect();
        for (cat, writers) in &s.routing {
            if cat == DISCARD {
                err(format!("routing: '{DISCARD}' must not be routed"));
            } else if !unique.contains(cat.as_str()) {
                err(format!(
                    "routing: category '{cat}' is not in classification.categories"
                ));
            }
            if writers.is_empty() {
                err(format!("routing: category '{cat}' has no writers"));
            }
            for w in writers {
                if !writer_ids.contains(w.as_str()) {
                    err(format!(
                        "routing: category '{cat}' routes to unknown writer '{w}'"
                    ));
                }
            }
        }
        for cat in cats.iter().filter(|c| *c != DISCARD) {
            if !s.routing.contains_key(cat) {
                err(format!("routing: category '{cat}' has no routing entry"));
            }
        }

        // Writers
        if self.writers.is_empty() {
            err("writers/profiles.toml defines no writers".into());
        }
        if writer_ids.len() != self.writers.len() {
            err("writers/profiles.toml contains duplicate writer ids".into());
        }
        for w in &self.writers {
            if !(0.0..=2.0).contains(&w.temperature) {
                err(format!("writer '{}': temperature must be 0.0..=2.0", w.id));
            }
            if w.word_range[0] == 0 || w.word_range[0] > w.word_range[1] {
                err(format!(
                    "writer '{}': word_range must be [min, max] with 0 < min <= max",
                    w.id
                ));
            }
            if w.min_publish_words
                .is_some_and(|m| m == 0 || m > w.word_range[0])
            {
                err(format!(
                    "writer '{}': min_publish_words must be between 1 and the word_range minimum",
                    w.id
                ));
            }
            for rel in std::iter::once(&w.persona).chain(w.skills.iter()) {
                let path = self.resolve_asset(rel, common_skills_dir);
                if !path.is_file() {
                    err(format!(
                        "writer '{}': file '{rel}' not found ({})",
                        w.id,
                        path.display()
                    ));
                }
            }
        }

        // Sources
        let mut names = HashSet::new();
        for src in &self.sources {
            if !names.insert(src.name.as_str()) {
                err(format!("sources: duplicate name '{}'", src.name));
            }
            if !src.url.starts_with("http://") && !src.url.starts_with("https://") {
                err(format!(
                    "source '{}': url must start with http(s)://",
                    src.name
                ));
            }
            if let Some(rt) = &src.reader_time {
                if src.kind != SourceKind::Schedule {
                    err(format!(
                        "source '{}': reader_time is only for kind = \"schedule\"",
                        src.name
                    ));
                }
                if jiff::tz::TimeZone::get(&rt.timezone).is_err() || rt.label.trim().is_empty() {
                    err(format!(
                        "source '{}': reader_time needs a known timezone and a label",
                        src.name
                    ));
                }
            }
            if src.kind == SourceKind::Html && src.link_selector.is_none() {
                err(format!(
                    "source '{}': kind = \"html\" requires link_selector",
                    src.name
                ));
            }
            if src.language.trim().is_empty() {
                err(format!("source '{}': language must not be empty", src.name));
            }
            if src.max_items == 0 {
                err(format!("source '{}': max_items must be > 0", src.name));
            }
            if src
                .url_contains
                .as_deref()
                .is_some_and(|f| f.trim().is_empty())
            {
                err(format!(
                    "source '{}': url_contains must not be empty",
                    src.name
                ));
            }
            for (key, value) in [
                ("link_selector", &src.link_selector),
                ("body_selector", &src.body_selector),
            ] {
                if let Some(v) = value
                    && let Err(e) = scraper::Selector::parse(v)
                {
                    err(format!(
                        "source '{}': {key} '{v}' is not a valid CSS selector: {e}",
                        src.name
                    ));
                }
            }
        }
        if let Some(rc) = &s.kb.roster_check {
            if rc.allowed_hosts.is_empty() {
                err("kb.roster_check.allowed_hosts must not be empty".into());
            }
            if let Err(e) = scraper::Selector::parse(&rc.json_selector) {
                err(format!(
                    "kb.roster_check.json_selector '{}' is not a valid CSS selector: {e}",
                    rc.json_selector
                ));
            }
            if rc.lists.is_empty() {
                err("kb.roster_check.lists must not be empty".into());
            }
            let mut relations = HashSet::new();
            for l in &rc.lists {
                if !relations.insert(l.relation.as_str()) {
                    err(format!(
                        "kb.roster_check.lists: relation '{}' is listed twice",
                        l.relation
                    ));
                }
                if !l.pointer.is_empty() && !l.pointer.starts_with('/') {
                    err(format!(
                        "kb.roster_check.lists: pointer '{}' must be empty or start with '/'",
                        l.pointer
                    ));
                }
                if l.name_field.trim().is_empty() {
                    err("kb.roster_check.lists: name_field must not be empty".into());
                }
            }
        }

        // Writers that need a source kind, and export typing
        let kinds: HashSet<SourceKind> = self.sources.iter().map(|s| s.kind).collect();
        for w in &self.writers {
            if let Some(k) = w.requires_source
                && !kinds.contains(&k)
            {
                err(format!(
                    "writer '{}': requires_source {k:?} but no source has that kind",
                    w.id
                ));
            }
        }
        let ex = &s.export;
        let typed = !ex.piece_types.is_empty();
        let has_rules = ex.default.is_some() || !ex.categories.is_empty() || !ex.writers.is_empty();
        if has_rules && !typed {
            err("export: rules need export.piece_types".into());
        }
        if typed && ex.default.is_none() {
            err("export: piece_types needs export.default".into());
        }
        for t in &ex.image_optional {
            if !ex.piece_types.contains(t) {
                err(format!(
                    "export.image_optional: '{t}' is not in export.piece_types"
                ));
            }
        }
        for (t, n) in &ex.embeds_min {
            if !ex.piece_types.contains(t) {
                err(format!(
                    "export.embeds_min: '{t}' is not in export.piece_types"
                ));
            }
            if *n == 0 {
                err(format!("export.embeds_min.{t}: 0 means no rule, remove it"));
            }
        }
        for (t, score) in &ex.embeds_optional_from {
            if !ex.embeds_min.contains_key(t) {
                err(format!(
                    "export.embeds_optional_from: '{t}' has no export.embeds_min rule"
                ));
            }
            if !(1..=10).contains(score) {
                err(format!(
                    "export.embeds_optional_from.{t}: {score} is not a score (1-10)"
                ));
            }
        }
        if let Some(yt) = &s.youtube {
            if yt.channels.is_empty() {
                err("youtube.channels: empty".into());
            }
            if yt.region.len() != 2 || !yt.region.chars().all(|c| c.is_ascii_uppercase()) {
                err(format!(
                    "youtube.region: '{}' is not a two-letter country code (ISO 3166-1, upper case)",
                    yt.region
                ));
            }
            let mut seen = std::collections::HashSet::new();
            for c in &yt.channels {
                let ok = c.len() == 24
                    && c.starts_with("UC")
                    && c.chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_');
                if !ok {
                    err(format!(
                        "youtube.channels: '{c}' is not a channel id (UC + 22 characters)"
                    ));
                }
                if !seen.insert(c) {
                    err(format!("youtube.channels: '{c}' listed twice"));
                }
            }
            if yt.prefer_titles.iter().any(|t| t.trim().is_empty()) {
                err("youtube.prefer_titles: empty entry".into());
            }
            if yt.max_per_story == 0 {
                err("youtube.max_per_story: must be at least 1".into());
            }
            for t in &yt.search_piece_types {
                if !ex.piece_types.contains(t) {
                    err(format!(
                        "youtube.search_piece_types: '{t}' is not in export.piece_types"
                    ));
                }
            }
        }
        for (t, tpl) in &ex.slugs {
            if !ex.piece_types.contains(t) {
                err(format!("export.slugs: '{t}' is not in export.piece_types"));
            }
            match placeholders(tpl) {
                Ok(names) => {
                    for name in names {
                        if !["home", "away", "day", "month", "year"].contains(&name) {
                            err(format!("export.slugs.{t}: unknown placeholder {{{name}}}"));
                        }
                    }
                }
                Err(e) => err(format!("export.slugs.{t}: {e}")),
            }
            if tpl.contains("{month}") && ex.month_names.len() != 12 {
                err(format!(
                    "export.slugs.{t}: {{month}} needs 12 export.month_names"
                ));
            }
        }
        for (kind, tpls) in &ex.embed_titles {
            if !["tweet", "youtube"].contains(&kind.as_str()) {
                err(format!(
                    "export.embed_titles: unknown embed kind '{kind}' (tweet, youtube)"
                ));
            }
            for tpl in tpls {
                match placeholders(tpl) {
                    Ok(names) => {
                        for name in names {
                            if !["author", "title"].contains(&name) {
                                err(format!(
                                    "export.embed_titles.{kind}: unknown placeholder {{{name}}}"
                                ));
                            }
                        }
                    }
                    Err(e) => err(format!("export.embed_titles.{kind}: {e}")),
                }
            }
            if !tpls
                .last()
                .is_some_and(|t| !t.contains('{') && !t.trim().is_empty())
            {
                err(format!(
                    "export.embed_titles.{kind}: the last title must be plain text (no placeholders)"
                ));
            }
        }
        if typed {
            for kind in ["tweet", "youtube"] {
                if !ex.embed_titles.contains_key(kind) {
                    err(format!(
                        "export: piece_types needs export.embed_titles.{kind} (embeds must have a title)"
                    ));
                }
            }
        }
        let rules = ex
            .default
            .iter()
            .map(|r| ("default".to_string(), r))
            .chain(
                ex.categories
                    .iter()
                    .map(|(c, r)| (format!("categories.{c}"), r)),
            )
            .chain(ex.writers.iter().map(|(w, r)| (format!("writers.{w}"), r)));
        for (key, r) in rules {
            if !ex.piece_types.contains(&r.piece_type) {
                err(format!(
                    "export.{key}: piece_type '{}' is not in export.piece_types",
                    r.piece_type
                ));
            }
            if r.subtype.trim().is_empty()
                || r.rumour_subtype
                    .as_deref()
                    .is_some_and(|s| s.trim().is_empty())
            {
                err(format!(
                    "export.{key}: subtype / rumour_subtype must not be empty"
                ));
            }
            if let Some(k) = r.requires_source
                && !kinds.contains(&k)
            {
                err(format!(
                    "export.{key}: requires_source {k:?} but no source has that kind"
                ));
            }
        }
        if ex
            .default
            .as_ref()
            .is_some_and(|d| d.requires_source.is_some())
        {
            err("export.default must not have requires_source".into());
        }
        for c in ex.categories.keys() {
            if c == DISCARD || !unique.contains(c.as_str()) {
                err(format!(
                    "export.categories: '{c}' must be a routable category"
                ));
            }
        }
        for w in ex.writers.keys() {
            if !writer_ids.contains(w.as_str()) {
                err(format!("export.writers: unknown writer '{w}'"));
            }
        }
        errors
    }

    /// Source kinds of the named sources of this area (names not configured are ignored).
    pub fn source_kinds<'a>(
        &self,
        names: impl IntoIterator<Item = &'a str>,
    ) -> HashSet<SourceKind> {
        names
            .into_iter()
            .filter_map(|n| self.sources.iter().find(|s| s.name == n).map(|s| s.kind))
            .collect()
    }

    /// Whether at least one of `writers` can work on a story with sources of these kinds (`requires_source`).
    pub fn can_write(&self, writers: &[String], kinds: &HashSet<SourceKind>) -> bool {
        writers.iter().any(|w| {
            self.writer(w)
                .is_ok_and(|p| p.requires_source.is_none_or(|k| kinds.contains(&k)))
        })
    }

    /// The piece a draft is for the export, or `None` when the area has no export typing.
    pub fn piece_of(
        &self,
        writer: &str,
        category: Option<&str>,
        rumour: bool,
        kinds: &HashSet<SourceKind>,
    ) -> Option<Piece> {
        let ex = &self.settings.export;
        let default = ex.default.as_ref()?;
        let met = |r: &PieceRule| r.requires_source.is_none_or(|k| kinds.contains(&k));
        let rule = ex
            .writers
            .get(writer)
            .filter(|r| met(r))
            .or_else(|| {
                category
                    .and_then(|c| ex.categories.get(c))
                    .filter(|r| met(r))
            })
            .unwrap_or(default);
        let subtype = match &rule.rumour_subtype {
            Some(s) if rumour => s,
            _ => &rule.subtype,
        };
        Some(Piece {
            piece_type: rule.piece_type.clone(),
            subtype: subtype.clone(),
            source: rule.requires_source,
        })
    }
}

fn read_toml<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    let text =
        fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    toml::from_str(&text).with_context(|| format!("invalid TOML in {}", path.display()))
}

fn dir_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    }

    #[test]
    fn repo_config_is_valid() {
        let cfg = Config::load(&repo_root()).expect("repo config must be valid");
        let nba = cfg.area("nba").unwrap();
        assert!(nba.settings.active);
        assert_eq!(nba.writers.len(), 5);
    }

    #[test]
    fn nba_word_ranges_accept_lean_live_drafts() {
        // ADR 024: faithful drafts backed by 6–8 S facts reached 128 (recap) and 144 (market) words.
        let cfg = Config::load(&repo_root()).unwrap();
        let nba = cfg.area("nba").unwrap();
        let fits = |writer: &str, words: u32| {
            let [min, max] = nba.writer(writer).unwrap().publish_range();
            (min..=max).contains(&words)
        };
        assert!(fits("recap", 128));
        assert!(fits("recap", 136));
        assert!(fits("market", 144));
        // Amendment 2027-01-02: clean drafts that told their whole sheet.
        assert!([104, 106, 110].iter().all(|w| fits("recap", *w)));
        assert!([97, 117, 133].iter().all(|w| fits("market", *w)));
        // Shorter recaps, and short analyst / explainer pieces, still go to a human.
        assert!(!fits("recap", 88));
        assert!(!fits("analyst", 219));
        assert!(!fits("explainer", 163));
        // The writer still aims at the old minimum, which also triggers its retry.
        assert_eq!(nba.writer("recap").unwrap().word_range[0], 120);
    }

    #[test]
    fn export_piece_follows_writer_then_category_with_its_source_then_default() {
        let cfg = Config::load(&repo_root()).unwrap();
        let nba = cfg.area("nba").unwrap();
        let kinds = |k: &[SourceKind]| k.iter().copied().collect::<HashSet<_>>();
        let p = |w: &str, c: Option<&str>, r: bool, k: &[SourceKind]| {
            nba.piece_of(w, c, r, &kinds(k))
                .map(|p| format!("{}/{}", p.piece_type, p.subtype))
        };
        let box_score = [SourceKind::Rss, SourceKind::Results];
        assert_eq!(
            p("recap", Some("games"), false, &box_score).unwrap(),
            "cronica/partido"
        );
        // A game story without a box score is not a chronicle (story 635 came from an article).
        assert_eq!(
            p("recap", Some("games"), false, &[SourceKind::Rss]).unwrap(),
            "noticia/general"
        );
        // Injury news written by the recap writer (632, 633, 650).
        assert_eq!(
            p("recap", Some("injuries"), false, &[SourceKind::Rss]).unwrap(),
            "noticia/lesiones"
        );
        // An attributed injury report stays an injury piece (650); a rumour without its own rule is "rumores".
        assert_eq!(
            p("recap", Some("injuries"), true, &[SourceKind::Rss]).unwrap(),
            "noticia/lesiones"
        );
        assert_eq!(
            p("analyst", Some("analysis"), true, &[SourceKind::Rss]).unwrap(),
            "noticia/rumores"
        );
        assert_eq!(
            p("explainer", Some("games"), true, &box_score).unwrap(),
            "noticia/explicativo"
        );
        assert_eq!(
            p("market", Some("trades"), true, &[SourceKind::Rss]).unwrap(),
            "noticia/rumores"
        );
        assert_eq!(
            p("preview", Some("previews"), false, &[SourceKind::Schedule]).unwrap(),
            "pronostico/previa"
        );
        assert_eq!(
            p("preview", Some("previews"), false, &[SourceKind::Rss]).unwrap(),
            "noticia/general"
        );
        assert_eq!(
            nba.writer("preview").unwrap().requires_source,
            Some(SourceKind::Schedule)
        );
    }

    #[test]
    fn export_rules_are_checked_against_types_categories_and_sources() {
        let root = repo_root();
        let mut area = Area::load(&root.join("config/areas/nba")).unwrap();
        area.settings.export.categories.insert(
            "nonsense".into(),
            PieceRule {
                piece_type: "podcast".into(),
                subtype: "x".into(),
                requires_source: None,
                rumour_subtype: None,
            },
        );
        area.settings.export.image_optional.push("video".into());
        area.settings.export.embeds_min.insert("video".into(), 1);
        area.settings.export.embeds_optional_from =
            BTreeMap::from([("cronica".into(), 9), ("noticia".into(), 11)]);
        if let Some(yt) = area.settings.youtube.as_mut() {
            yt.channels.push("not-a-channel".into());
            yt.region = "Spain".into();
            yt.search_piece_types.push("video".into());
        }
        area.sources.retain(|s| s.kind != SourceKind::Schedule);
        let errors = area.validate(&root.join("config/skills")).join("\n");
        assert!(
            errors.contains("'podcast' is not in export.piece_types"),
            "{errors}"
        );
        assert!(
            errors.contains("'nonsense' must be a routable category"),
            "{errors}"
        );
        assert!(errors.contains("image_optional: 'video'"), "{errors}");
        assert!(errors.contains("embeds_min: 'video'"), "{errors}");
        assert!(
            errors.contains("embeds_optional_from: 'cronica' has no"),
            "{errors}"
        );
        assert!(
            errors.contains("embeds_optional_from.noticia: 11 is not a score"),
            "{errors}"
        );
        assert!(
            errors.contains("'not-a-channel' is not a channel id"),
            "{errors}"
        );
        assert!(errors.contains("search_piece_types: 'video'"), "{errors}");
        assert!(errors.contains("youtube.region: 'Spain'"), "{errors}");
        assert!(
            errors.contains("writer 'preview': requires_source Schedule"),
            "{errors}"
        );
        assert!(
            errors.contains("export.categories.previews: requires_source Schedule"),
            "{errors}"
        );
    }

    #[test]
    fn template_area_is_valid_apart_from_its_id() {
        let root = repo_root();
        let area = Area::load(&root.join("config/areas/_template")).unwrap();
        let errors = area.validate(&root.join("config/skills"));
        // The template's id is a placeholder, so only the folder-name check may fail.
        assert!(
            errors.iter().all(|e| e.contains("folder name")),
            "{errors:?}"
        );
    }

    /// Copies the real `nba` area into a temp repo so tests can break it.
    fn temp_repo() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        copy_dir(&repo_root().join("config"), &tmp.path().join("config"));
        fs::create_dir_all(tmp.path().join("kb")).unwrap();
        fs::copy(
            repo_root().join("kb/relations.toml"),
            tmp.path().join("kb/relations.toml"),
        )
        .unwrap();
        tmp
    }

    fn copy_dir(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for entry in fs::read_dir(from).unwrap() {
            let p = entry.unwrap().path();
            let dest = to.join(p.file_name().unwrap());
            if p.is_dir() {
                copy_dir(&p, &dest)
            } else {
                fs::copy(&p, &dest).unwrap();
            }
        }
    }

    fn edit(path: &Path, from: &str, to: &str) {
        let text = fs::read_to_string(path).unwrap();
        assert!(
            text.contains(from),
            "pattern not found in {}",
            path.display()
        );
        fs::write(path, text.replacen(from, to, 1)).unwrap();
    }

    fn load_err(root: &Path) -> String {
        format!("{:#}", Config::load(root).unwrap_err())
    }

    #[test]
    fn detects_routing_to_unknown_writer() {
        let tmp = temp_repo();
        edit(
            &tmp.path().join("config/areas/nba/area.toml"),
            r#"trades          = ["market"]"#,
            r#"trades = ["ghost"]"#,
        );
        assert!(load_err(tmp.path()).contains("unknown writer 'ghost'"));
    }

    #[test]
    fn detects_missing_skill_file() {
        let tmp = temp_repo();
        fs::remove_file(tmp.path().join("config/skills/rigorous_tone.md")).unwrap();
        assert!(load_err(tmp.path()).contains("@common/rigorous_tone.md"));
    }

    #[test]
    fn detects_unrouted_category() {
        let tmp = temp_repo();
        edit(
            &tmp.path().join("config/areas/nba/area.toml"),
            r#""draft","#,
            r#""draft", "rumours_mill","#,
        );
        assert!(load_err(tmp.path()).contains("'rumours_mill' has no routing entry"));
    }

    #[test]
    fn detects_description_of_unknown_category() {
        let tmp = temp_repo();
        edit(
            &tmp.path().join("config/areas/nba/area.toml"),
            "[classification.descriptions]",
            "[classification.descriptions]\nrumours_mill = \"x\"",
        );
        assert!(
            load_err(tmp.path()).contains("'rumours_mill' is not in classification.categories")
        );
    }

    #[test]
    fn rejects_unknown_keys() {
        let tmp = temp_repo();
        edit(
            &tmp.path().join("config/global.toml"),
            "num_ctx = 8192",
            "num_ctx = 8192\nnum_ctxx = 1",
        );
        assert!(load_err(tmp.path()).contains("global.toml"));
    }

    #[test]
    fn reader_time_needs_a_known_timezone() {
        let tmp = temp_repo();
        let sources = tmp.path().join("config/areas/nba/sources.toml");
        edit(&sources, "Europe/Madrid", "Europe/Nowhere");
        assert!(load_err(tmp.path()).contains("known timezone"));
    }

    #[test]
    fn html_source_requires_link_selector() {
        let tmp = temp_repo();
        add_source(tmp.path(), r#"kind = "html""#);
        assert!(load_err(tmp.path()).contains("requires link_selector"));
    }

    #[test]
    fn detects_invalid_css_selector() {
        let tmp = temp_repo();
        add_source(tmp.path(), "kind = \"rss\"\nbody_selector = \"div[\"");
        assert!(load_err(tmp.path()).contains("not a valid CSS selector"));
    }

    #[test]
    fn rejects_empty_url_contains() {
        let tmp = temp_repo();
        add_source(tmp.path(), "kind = \"rss\"\nurl_contains = \" \"");
        assert!(load_err(tmp.path()).contains("url_contains must not be empty"));
    }

    #[test]
    fn roster_check_relation_must_exist() {
        let tmp = temp_repo();
        edit(
            &tmp.path().join("config/areas/nba/area.toml"),
            r#"relation = "coaches""#,
            r#"relation = "trains""#,
        );
        assert!(load_err(tmp.path()).contains("relation 'trains' is not in kb/relations.toml"));
    }

    #[test]
    fn roster_check_rejects_bad_pointer_and_selector() {
        let tmp = temp_repo();
        let area = tmp.path().join("config/areas/nba/area.toml");
        edit(&area, r#"pointer = "/props"#, r#"pointer = "props"#);
        edit(
            &area,
            r#"json_selector = "script#__NEXT_DATA__""#,
            r#"json_selector = "script[""#,
        );
        let e = load_err(tmp.path());
        assert!(e.contains("must be empty or start with '/'"), "{e}");
        assert!(e.contains("json_selector 'script[' is not a valid"), "{e}");
    }

    /// Appends an inactive source with the given extra keys to the nba area.
    fn add_source(root: &Path, extra: &str) {
        let path = root.join("config/areas/nba/sources.toml");
        let mut text = fs::read_to_string(&path).unwrap();
        text.push_str(&format!(
            "\n[[sources]]\nname = \"Test source\"\nactive = false\nlanguage = \"en\"\n\
             url = \"https://example.com/feed\"\n{extra}\n"
        ));
        fs::write(&path, text).unwrap();
    }

    #[test]
    fn extra_quota_needs_a_routable_category() {
        let tmp = temp_repo();
        let area = tmp.path().join("config/areas/nba/area.toml");
        edit(
            &area,
            "extra_daily_quota = { previews = 5, games = 8 }",
            "extra_daily_quota = { ghost = 2 }",
        );
        assert!(load_err(tmp.path()).contains("extra_daily_quota"));
        edit(&area, "ghost = 2", "previews = 0");
        assert!(load_err(tmp.path()).contains("must be > 0"));
    }

    #[test]
    fn always_pass_needs_a_quota_and_routed_writers() {
        let tmp = temp_repo();
        let area = tmp.path().join("config/areas/nba/area.toml");
        let rule = "results = { category = \"games\", writers = [\"recap\"] }";
        edit(&area, rule, &rule.replace("recap", "market"));
        assert!(load_err(tmp.path()).contains("must be routed"));
        edit(
            &area,
            &rule.replace("recap", "market"),
            "results = { category = \"trades\", writers = [\"market\"] }",
        );
        assert!(load_err(tmp.path()).contains("needs an extra_daily_quota"));
    }

    #[test]
    fn first_pass_needs_an_active_source_of_that_kind() {
        let tmp = temp_repo();
        let area = tmp.path().join("config/areas/nba/area.toml");
        edit(&area, "first_pass = \"results\"", "first_pass = \"html\"");
        let sources = tmp.path().join("config/areas/nba/sources.toml");
        let text = std::fs::read_to_string(&sources).unwrap();
        std::fs::write(&sources, text.replace("kind = \"html\"", "kind = \"rss\"")).unwrap();
        assert!(load_err(tmp.path()).contains("general.first_pass"));
    }

    #[test]
    fn a_story_needs_a_writer_whose_required_source_it_has() {
        let cfg = Config::load(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        let nba = cfg.area("nba").unwrap();
        let preview = ["preview".to_string()];
        assert!(!nba.can_write(&preview, &HashSet::from([SourceKind::Rss])));
        assert!(nba.can_write(&preview, &HashSet::from([SourceKind::Schedule])));
        assert!(nba.can_write(&["recap".into()], &HashSet::from([SourceKind::Rss])));
    }

    #[test]
    fn category_threshold_needs_a_routable_category_and_range() {
        let tmp = temp_repo();
        let area = tmp.path().join("config/areas/nba/area.toml");
        edit(
            &area,
            "category_threshold = { previews = 5 }",
            "category_threshold = { ghost = 5 }",
        );
        assert!(load_err(tmp.path()).contains("category_threshold: 'ghost'"));
        edit(&area, "ghost = 5", "previews = 11");
        assert!(load_err(tmp.path()).contains("must be 1..=10"));
    }

    #[test]
    fn digests_cover_every_piece_type_once_with_valid_times() {
        let tmp = temp_repo();
        let global = tmp.path().join("config/global.toml");
        edit(
            &global,
            "piece_types = [\"pronostico\"]",
            "piece_types = [\"noticia\"]",
        );
        let err = load_err(tmp.path());
        assert!(
            err.contains("piece type 'noticia' is listed by two digests"),
            "{err}"
        );
        assert!(
            err.contains("no digest carries piece type 'pronostico'"),
            "{err}"
        );
        edit(
            &global,
            "piece_types = [\"noticia\"]\nnot_before",
            "piece_types = [\"pronostico\"]\nnot_before",
        );
        edit(&global, "not_before = \"10:00\"", "not_before = \"tarde\"");
        assert!(load_err(tmp.path()).contains("not_before must be HH:MM"));
        edit(&global, "not_before = \"tarde\"", "not_before = \"10:00\"");
        edit(&global, "id = \"previas\"", "id = \"noticias\"");
        assert!(load_err(tmp.path()).contains("id 'noticias' must be unique"));
    }

    #[test]
    fn enabled_delivery_needs_recipients_and_a_known_transport() {
        let tmp = temp_repo();
        let global = tmp.path().join("config/global.toml");
        // Independent of the values the real config ships with: enabled, no recipients, no sender.
        let text = fs::read_to_string(&global).unwrap();
        let text: String = text
            .lines()
            .map(|l| match l.split('=').next().map(str::trim) {
                Some("enabled") => "enabled = true".to_string(),
                Some("to") => "to = []".to_string(),
                Some("from") => "from = \"\"".to_string(),
                _ => l.to_string(),
            })
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&global, text).unwrap();
        let err = load_err(tmp.path());
        assert!(
            err.contains("delivery.to") && err.contains("delivery.from"),
            "{err}"
        );
        edit(&global, "to = []", "to = [\"a@b.es\"]");
        edit(&global, "from = \"\"", "from = \"N <n@b.es>\"");
        assert!(Config::load(tmp.path()).is_ok());
        edit(
            &global,
            "transport = \"resend\"",
            "transport = \"carrier-pigeon\"",
        );
        assert!(load_err(tmp.path()).contains("delivery.transport"));
    }
}
