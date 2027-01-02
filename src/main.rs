//! `newsroom` CLI entry point. Design: docs/PLAN.md. Current status: docs/STATUS.md.

mod cloud;
mod config;
mod db;
mod dedup;
mod deliver;
mod editor;
mod envfile;
mod facts;
mod fetcher;
mod kb;
mod kb_import;
mod kb_rosters;
mod kfacts;
mod llm;
mod ollama;
mod output;
mod pipeline;
mod prefilter;
mod progress;
mod same_event;
mod scores;
mod serve;
mod sysd;
mod verifier;
mod verifier_b;
mod writer;
mod youtube;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use config::Config;
use std::path::PathBuf;
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(
    name = "newsroom",
    version,
    about = "Local multi-agent newsroom (Rust + Ollama)"
)]
struct Cli {
    /// Repo root containing config/, kb/ and system_prompts/.
    #[arg(long, global = true, default_value = ".", env = "NEWSROOM_ROOT")]
    root: PathBuf,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Full pipeline for all active areas (or one).
    Run {
        #[arg(long)]
        area: Option<String>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Fetch RSS/HTML sources.
    Fetch {
        #[arg(long)]
        area: Option<String>,
        /// Print what would be stored instead of writing to the database.
        #[arg(long)]
        dry_run: bool,
        /// With --dry-run: also download and extract the body of the first N items per source.
        #[arg(long, default_value_t = 0)]
        bodies: usize,
        /// With --bodies: print the whole extracted text instead of a preview.
        #[arg(long)]
        full_body: bool,
    },
    /// Score and route fetched items with the editor agent.
    Evaluate {
        #[arg(long)]
        area: Option<String>,
        #[arg(long)]
        limit: Option<usize>,
        /// Score a labelled set (TOML) instead of the database and report accuracy.
        #[arg(long, value_name = "FILE")]
        labelled: Option<PathBuf>,
        /// Run the same-event battery (TOML, ADR 037) instead: missed and false duplicates, no database.
        #[arg(long, value_name = "FILE", conflicts_with = "labelled")]
        same_event: Option<PathBuf>,
    },
    /// Download approved articles and build their fact sheets (ADR 014).
    Facts {
        #[arg(long)]
        area: Option<String>,
        /// Process at most this many stories.
        #[arg(long)]
        limit: Option<usize>,
        /// Override the facts model (`cloud:<id>` for the remote backend, ADR 020).
        #[arg(long, value_name = "SPEC")]
        model: Option<String>,
    },
    /// Generate drafts.
    Write {
        #[arg(long)]
        area: Option<String>,
        #[arg(long)]
        writer: Option<String>,
        /// Print the assembled prompt instead of generating (requires --area and --writer).
        #[arg(long)]
        show_prompt: bool,
        /// Generate at most this many drafts.
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Verify drafts against their fact sheets.
    Verify {
        #[arg(long)]
        area: Option<String>,
        /// Also re-check drafts that were already verified.
        #[arg(long)]
        all: bool,
        /// Only re-check drafts of this story id (use with --all for one needs_review draft).
        #[arg(long)]
        story: Option<i64>,
        /// Deterministic checks only (no Ollama, nothing stored).
        #[arg(long)]
        no_llm: bool,
        /// Run the checks on labelled trap drafts (TOML), no DB access.
        #[arg(long)]
        labelled: Option<PathBuf>,
        /// Audit: run A + B and print the findings, but never repair, retry or store anything (files and DB untouched).
        #[arg(long)]
        audit: bool,
        /// Override the verifier model (`cloud:<id>` for the remote backend, ADR 020).
        #[arg(long, value_name = "SPEC")]
        model: Option<String>,
    },
    /// Email the day's publishable drafts as one digest (ADR 028). Saves `digest.html` next to the drafts.
    Deliver {
        #[arg(long)]
        area: Option<String>,
        /// Output day folder (YYYY-MM-DD); default today.
        #[arg(long)]
        day: Option<String>,
        /// Render and save the digest only: send nothing, record nothing.
        #[arg(long)]
        dry_run: bool,
        /// Send even if this day was already delivered (and before a digest's `not_before`).
        #[arg(long)]
        force: bool,
        /// Only this digest of `[[delivery.digests]]` (e.g. previas), whatever its `not_before`.
        #[arg(long)]
        digest: Option<String>,
    },
    /// Match uploads of the area's official YouTube channels to recent stories (ADR 033; needs YOUTUBE_API_KEY).
    Videos {
        #[arg(long)]
        area: Option<String>,
    },
    /// Write the day's publishable drafts as `export.json` (for another app; independent of the email).
    Export {
        #[arg(long)]
        area: Option<String>,
        /// Output day folder (YYYY-MM-DD); default today.
        #[arg(long)]
        day: Option<String>,
    },
    /// Local dashboard: timer status, schedule, pipeline, last run; install/enable/run controls (ADR 021).
    Serve {
        /// Port on 127.0.0.1.
        #[arg(long, default_value_t = 8787)]
        port: u16,
    },
    /// Knowledge base tools.
    Kb {
        #[command(subcommand)]
        command: KbCommand,
    },
    /// Configuration tools.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
}

#[derive(Subcommand)]
enum KbCommand {
    /// Check cards: ids, relations, aliases, overlapping validity, fact sources.
    Validate {
        #[arg(long)]
        area: Option<String>,
    },
    /// Show the entities a text mentions and the relations between them on a date.
    Search {
        text: String,
        #[arg(long)]
        area: Option<String>,
        /// Date the relations must be valid on (YYYY-MM-DD; default: today).
        #[arg(long)]
        date: Option<String>,
    },
    /// Create cards from a JSON import file (ADR 011). Never edits existing cards.
    Import {
        file: PathBuf,
        #[arg(long)]
        area: String,
        /// Print the report without writing cards.
        #[arg(long)]
        dry_run: bool,
    },
    /// Compare the KB with each team card's public roster page (ADR 012). Writes a report to
    /// kb/_proposals/<area>/; never edits cards.
    CheckRosters {
        #[arg(long)]
        area: String,
    },
    /// List the reports in kb/_proposals/ (newest first) for human review.
    Proposals {
        #[arg(long)]
        area: Option<String>,
    },
}

#[derive(Subcommand)]
enum ConfigCommand {
    /// Validate config/ and print a summary.
    Check,
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    envfile::load(&cli.root)?;
    let cfg = Config::load(&cli.root)?;

    match cli.command {
        Command::Config {
            command: ConfigCommand::Check,
        } => config_check(&cfg),
        Command::Write {
            area: Some(area),
            writer: Some(writer),
            show_prompt: true,
            ..
        } => {
            let area = cfg.area(&area)?;
            let writer = area.writer(&writer)?;
            print!("{}", writer::assemble_prompt(&cfg, area, writer, None)?);
            Ok(())
        }
        Command::Write {
            show_prompt: true, ..
        } => bail!("--show-prompt requires --area and --writer"),
        Command::Deliver {
            area,
            day,
            dry_run,
            force,
            digest,
        } => deliver_digest(
            &cfg,
            area.as_deref(),
            day.as_deref(),
            dry_run,
            force,
            digest.as_deref(),
        ),
        Command::Videos { area } => match_videos(&cfg, area.as_deref()),
        Command::Export { area, day } => export_day(&cfg, area.as_deref(), day.as_deref()),
        Command::Serve { port } => tokio::runtime::Runtime::new()?.block_on(serve::run(&cfg, port)),
        Command::Run { area, dry_run } => run_pipeline(&cfg, area.as_deref(), dry_run),
        Command::Fetch {
            area,
            dry_run: true,
            bodies,
            full_body,
        } => fetch_dry_run(&cfg, area.as_deref(), bodies, full_body),
        Command::Fetch {
            area, bodies: 0, ..
        } => fetch_store(&cfg, area.as_deref()),
        Command::Fetch { .. } => bail!("--bodies/--full-body only work with --dry-run"),
        Command::Evaluate {
            area: Some(area),
            labelled: Some(file),
            ..
        } => {
            let area = cfg.area(&area)?;
            let ollama = llm::Llm::new(&cfg.global)?;
            tokio::runtime::Runtime::new()?
                .block_on(editor::eval_labelled(&cfg, area, &ollama, &file))
        }
        Command::Evaluate {
            area: Some(area),
            same_event: Some(file),
            ..
        } => {
            let area = cfg.area(&area)?;
            let llm = llm::Llm::new(&cfg.global)?;
            tokio::runtime::Runtime::new()?
                .block_on(same_event::eval_battery(&cfg, area, &llm, &file))
        }
        Command::Evaluate {
            same_event: Some(_),
            ..
        } => bail!("--same-event requires --area"),
        Command::Evaluate {
            labelled: Some(_), ..
        } => bail!("--labelled requires --area"),
        Command::Evaluate { area, limit, .. } => evaluate(&cfg, area.as_deref(), limit, None),
        Command::Facts { area, limit, model } => {
            let model = parse_model(model.as_deref())?;
            build_facts(&cfg, area.as_deref(), limit, model.as_ref())
        }
        Command::Write {
            area,
            writer,
            limit,
            ..
        } => write_drafts(&cfg, area.as_deref(), writer.as_deref(), limit),
        Command::Verify {
            area: Some(area),
            labelled: Some(file),
            no_llm,
            model,
            ..
        } => {
            let area = cfg.area(&area)?;
            let model = parse_model(model.as_deref())?;
            let ollama = if no_llm {
                None
            } else {
                Some(llm::Llm::new(&cfg.global)?)
            };
            tokio::runtime::Runtime::new()?.block_on(verifier::eval_labelled(
                &cfg,
                area,
                ollama.as_ref(),
                &file,
                model.as_ref(),
            ))
        }
        Command::Verify {
            labelled: Some(_), ..
        } => bail!("--labelled requires --area"),
        Command::Verify {
            area,
            all,
            story,
            no_llm,
            audit,
            model,
            ..
        } => {
            let model = parse_model(model.as_deref())?;
            verify(
                &cfg,
                area.as_deref(),
                all,
                story,
                no_llm,
                audit,
                model.as_ref(),
            )
        }
        Command::Kb {
            command: KbCommand::Validate { area },
        } => kb_validate(&cfg, area.as_deref()),
        Command::Kb {
            command: KbCommand::Search { text, area, date },
        } => kb_search(&cfg, area.as_deref(), &text, date.as_deref()),
        Command::Kb {
            command:
                KbCommand::Import {
                    file,
                    area,
                    dry_run,
                },
        } => kb_import(&cfg, &area, &file, dry_run),
        Command::Kb {
            command: KbCommand::CheckRosters { area },
        } => kb_check_rosters(&cfg, &area),
        Command::Kb {
            command: KbCommand::Proposals { area },
        } => kb_proposals(&cfg, area.as_deref()),
    }
}

/// `--model`: `cloud:<id>` selects the remote backend, anything else a local Ollama model.
fn parse_model(spec: Option<&str>) -> Result<Option<config::ModelSpec>> {
    match spec {
        Some(s) => Ok(Some(s.parse()?)),
        None => Ok(None),
    }
}

fn config_check(cfg: &Config) -> Result<()> {
    println!("Configuration OK ({})", cfg.root.display());
    println!(
        "Models: editor={} facts={} verifier={}",
        cfg.global.models.editor, cfg.global.models.facts, cfg.global.models.verifier
    );
    for area in &cfg.areas {
        let s = &area.settings;
        let active_sources = area.sources.iter().filter(|x| x.active).count();
        println!(
            "- {} ({}){}: {} categories, {} writers [{}], {}/{} sources active",
            s.id,
            s.name,
            if s.active { "" } else { " [inactive]" },
            s.classification.categories.len(),
            area.writers.len(),
            area.writers
                .iter()
                .map(|w| w.id.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            active_sources,
            area.sources.len(),
        );
    }
    Ok(())
}

fn fetch_dry_run(cfg: &Config, area: Option<&str>, bodies: usize, full: bool) -> Result<()> {
    let areas = cfg.selected_areas(area)?;
    let http = fetcher::Http::new(&cfg.global.scraping)?;
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async {
        for area in areas {
            println!("# Area {}", area.id());
            let results = fetcher::fetch_area(&http, area).await;
            if results.is_empty() {
                println!("(no active sources)");
            }
            for r in results {
                let items = match r.items {
                    Ok(items) => items,
                    Err(e) => {
                        println!("\n## {} — ERROR: {e:#}", r.source.name);
                        continue;
                    }
                };
                println!(
                    "\n## {} ({}) — {} items",
                    r.source.name,
                    r.source.language,
                    items.len()
                );
                for item in &items {
                    let date = item
                        .published_at
                        .map_or_else(|| "no date".to_string(), |t| t.to_string());
                    println!("- [{date}] {}\n  {}", item.title, item.url);
                    if let Some(summary) = &item.summary {
                        let short: String = summary.chars().take(160).collect();
                        println!("  > {short}");
                    }
                }
                for item in items.iter().take(bodies) {
                    print_body(&http, item, full).await;
                }
            }
        }
    });
    Ok(())
}

/// Database file, relative to the repo root (git-ignored).
pub(crate) const DB_PATH: &str = "data/news.db";

fn fetch_store(cfg: &Config, area: Option<&str>) -> Result<()> {
    let areas = cfg.selected_areas(area)?;
    let http = fetcher::Http::new(&cfg.global.scraping)?;
    let mut db = db::Db::open(&cfg.root.join(DB_PATH))?;
    let runtime = tokio::runtime::Runtime::new()?;
    for area in areas {
        println!("# Area {}", area.id());
        // KB entities group the same story across languages (ADR 013); no KB → titles only.
        let tagger = if cfg.root.join("kb").join(area.id()).is_dir() {
            Some(kb::Tagger::new(kb::Kb::load(&cfg.root, area.id())?)?)
        } else {
            None
        };
        let results = runtime.block_on(fetcher::fetch_area(&http, area));
        let all_failed = !results.is_empty() && results.iter().all(|r| r.items.is_err());
        let (mut new_total, mut joined_total) = (0, 0);
        for r in results {
            let items = match r.items {
                Ok(items) => items,
                Err(e) => {
                    println!("- {}: ERROR {e:#}", r.source.name);
                    continue;
                }
            };
            let (mut new, mut joined, mut seen) = (0, 0, 0);
            for item in &items {
                // Results and schedule sources carry one game per item: never grouped (ADR 032, ADR 030),
                // or a new preview would join an older, already evaluated story of the same teams.
                let own_story = matches!(
                    r.source.kind,
                    config::SourceKind::Results | config::SourceKind::Schedule
                );
                match db.store_item_as(area.id(), item, tagger.as_ref(), own_story)? {
                    db::Stored::Seen => seen += 1,
                    db::Stored::Joined { .. } => joined += 1,
                    db::Stored::NewStory { .. } => new += 1,
                }
            }
            println!(
                "- {}: {} items, {} new ({} joined an existing story), {} already known",
                r.source.name,
                items.len(),
                new + joined,
                joined,
                seen
            );
            new_total += new + joined;
            joined_total += joined;
        }
        println!("Stored {new_total} new articles, {joined_total} grouped into existing stories.");
        if all_failed {
            bail!("no source of area '{}' could be read", area.id());
        }
        let groups = db.multi_article_stories(area.id(), 10)?;
        if !groups.is_empty() {
            println!("\nLatest multi-source stories:");
            for (title, arts) in groups {
                println!("* {title}");
                for (source, t) in arts {
                    println!("    - [{source}] {t}");
                }
            }
        }
    }
    Ok(())
}

fn write_drafts(
    cfg: &Config,
    area: Option<&str>,
    writer: Option<&str>,
    limit: Option<usize>,
) -> Result<()> {
    let areas = cfg.selected_areas(area)?;
    let ollama = llm::Llm::new(&cfg.global)?;
    let db = db::Db::open(&cfg.root.join(DB_PATH))?;
    let runtime = tokio::runtime::Runtime::new()?;
    for area in areas {
        println!("# Area {}", area.id());
        runtime.block_on(writer::run(cfg, area, &db, &ollama, writer, limit))?;
    }
    Ok(())
}

fn evaluate(
    cfg: &Config,
    area: Option<&str>,
    limit: Option<usize>,
    only: Option<config::SourceKind>,
) -> Result<()> {
    let areas = cfg.selected_areas(area)?;
    let ollama = llm::Llm::new(&cfg.global)?;
    let mut db = db::Db::open(&cfg.root.join(DB_PATH))?;
    let runtime = tokio::runtime::Runtime::new()?;
    for area in areas {
        println!("# Area {}", area.id());
        runtime.block_on(editor::run(cfg, area, &mut db, &ollama, limit, only))?;
    }
    Ok(())
}

fn build_facts(
    cfg: &Config,
    area: Option<&str>,
    limit: Option<usize>,
    model: Option<&config::ModelSpec>,
) -> Result<()> {
    let areas = cfg.selected_areas(area)?;
    let ollama = llm::Llm::new(&cfg.global)?;
    let http = fetcher::Http::new(&cfg.global.scraping)?;
    let mut db = db::Db::open(&cfg.root.join(DB_PATH))?;
    let runtime = tokio::runtime::Runtime::new()?;
    for area in areas {
        println!("# Area {}", area.id());
        let tagger = if cfg.root.join("kb").join(area.id()).is_dir() {
            Some(kb::Tagger::new(kb::Kb::load(&cfg.root, area.id())?)?)
        } else {
            None
        };
        runtime.block_on(facts::run(
            cfg,
            area,
            &mut db,
            &ollama,
            &http,
            tagger.as_ref(),
            limit,
            model,
        ))?;
    }
    Ok(())
}

async fn print_body(http: &fetcher::Http, item: &fetcher::Item, full: bool) {
    println!("\n### Body: {}", item.title);
    match fetcher::fetch_body(http, item).await {
        Ok(ex) => {
            let limit = if full { usize::MAX } else { 400 };
            let preview: String = ex.text.chars().take(limit).collect();
            println!(
                "method={} chars={} paragraphs={}\n{preview}…",
                ex.method,
                ex.text.chars().count(),
                ex.text.split("\n\n").count()
            );
        }
        Err(e) => println!("ERROR: {e:#}"),
    }
}

fn kb_validate(cfg: &Config, area: Option<&str>) -> Result<()> {
    let mut errors = 0;
    for area in cfg.selected_areas(area)? {
        let kb = kb::Kb::load(&cfg.root, area.id())?;
        let counts: Vec<String> = kb::Kind::ALL
            .iter()
            .map(|k| format!("{} {}", kb.count(*k), k.dir()))
            .collect();
        println!(
            "# Area {}: {} cards ({})",
            area.id(),
            kb.cards.len(),
            counts.join(", ")
        );
        for i in kb.validate() {
            let tag = match i.severity {
                kb::Severity::Error => {
                    errors += 1;
                    "ERROR"
                }
                kb::Severity::Warning => "warn ",
            };
            println!("{tag} {}: {}", i.card, i.message);
        }
    }
    if errors > 0 {
        bail!("{errors} KB error(s)");
    }
    println!("KB OK");
    Ok(())
}

fn kb_import(cfg: &Config, area: &str, file: &std::path::Path, dry_run: bool) -> Result<()> {
    let area = cfg.area(area)?;
    let today = jiff::ZonedDateTime::now().date();
    if kb_import::run(&cfg.root, area.id(), file, today, dry_run)?.is_some() {
        kb_validate(cfg, Some(area.id()))?;
    }
    Ok(())
}

fn kb_check_rosters(cfg: &Config, area: &str) -> Result<()> {
    let area = cfg.area(area)?;
    let Some(rc) = &area.settings.kb.roster_check else {
        bail!("area '{}' has no [kb.roster_check] in area.toml", area.id());
    };
    let http = fetcher::Http::new(&cfg.global.scraping)?;
    let today = jiff::ZonedDateTime::now().date();
    tokio::runtime::Runtime::new()?.block_on(kb_rosters::run(
        &cfg.root,
        area.id(),
        rc,
        &http,
        today,
    ))?;
    Ok(())
}

fn kb_search(cfg: &Config, area: Option<&str>, text: &str, date: Option<&str>) -> Result<()> {
    let date = match date {
        Some(d) => d
            .parse()
            .map_err(|e| anyhow::anyhow!("--date '{d}': {e}"))?,
        None => jiff::ZonedDateTime::now().date(),
    };
    for area in cfg.selected_areas(area)? {
        let kb = kb::Kb::load(&cfg.root, area.id())?;
        let index = kb::AliasIndex::build(&kb)?;
        let scan = index.scan(&kb, text, date);
        println!(
            "# Area {} on {date}: {} entities",
            area.id(),
            scan.mentions.len()
        );
        for m in &scan.mentions {
            let c = &kb.cards[m.card];
            println!(
                "- {} ({}, {}) ×{} via {}{}  [updated {}]",
                c.name,
                c.kind,
                c.id,
                m.count,
                m.terms.join(", "),
                if m.via_context { " (context)" } else { "" },
                c.updated
            );
        }
        for (term, candidates) in &scan.unresolved {
            let names: Vec<&str> = candidates
                .iter()
                .map(|&i| kb.cards[i].id.as_str())
                .collect();
            println!("- unresolved ambiguous '{term}': {}", names.join(" | "));
        }
        let ids: Vec<usize> = scan.mentions.iter().map(|m| m.card).collect();
        let paths = kb.paths(&ids, date);
        if !paths.is_empty() {
            println!("Relations:");
            for p in paths {
                println!("  {}", kb.describe_path(&p));
            }
        }
    }
    Ok(())
}

fn verify(
    cfg: &Config,
    area: Option<&str>,
    all: bool,
    story: Option<i64>,
    no_llm: bool,
    audit: bool,
    model: Option<&config::ModelSpec>,
) -> Result<()> {
    let db = db::Db::open(&cfg.root.join(DB_PATH))?;
    let ollama = if no_llm {
        None
    } else {
        Some(llm::Llm::new(&cfg.global)?)
    };
    let runtime = tokio::runtime::Runtime::new()?;
    for area in cfg.selected_areas(area)? {
        println!("# Area {}", area.id());
        runtime.block_on(verifier::run(
            cfg,
            area,
            &db,
            ollama.as_ref(),
            all,
            story,
            audit,
            model,
        ))?;
    }
    Ok(())
}

/// `deliver`: digest of the day's publishable drafts, per area (ADR 028). A failing area fails the command.
fn deliver_digest(
    cfg: &Config,
    area: Option<&str>,
    day: Option<&str>,
    dry_run: bool,
    force: bool,
    digest: Option<&str>,
) -> Result<()> {
    let day = day.map_or_else(
        || jiff::ZonedDateTime::now().date().to_string(),
        str::to_string,
    );
    let db = db::Db::open(&cfg.root.join(DB_PATH))?;
    let rt = tokio::runtime::Runtime::new()?;
    let mut failed = false;
    let d = &cfg.global.delivery;
    if d.enabled && !dry_run && d.transport == "resend" {
        let urls = [d.api_url.clone()];
        rt.block_on(pipeline::wait_until(
            "Email API",
            pipeline::STARTUP_WAIT,
            pipeline::STARTUP_POLL,
            async || pipeline::any_host_reachable(&urls).await,
        ));
    }
    for area in cfg.selected_areas(area)? {
        let opts = deliver::Options {
            dry_run,
            force,
            digest: digest.map(str::to_string),
        };
        match rt.block_on(deliver::deliver(cfg, &db, area, &day, opts)) {
            Ok(out) => println!("{}: {}", area.id(), out.message),
            Err(e) => {
                failed = true;
                eprintln!("{}: delivery failed: {e:#}", area.id());
            }
        }
    }
    if failed {
        bail!("delivery failed");
    }
    Ok(())
}

/// `export`: `output/<area>/<day>/export.json` with the publishable drafts, one file per area.
fn export_day(cfg: &Config, area: Option<&str>, day: Option<&str>) -> Result<()> {
    let day = day.map_or_else(
        || jiff::ZonedDateTime::now().date().to_string(),
        str::to_string,
    );
    let db = db::Db::open(&cfg.root.join(DB_PATH))?;
    for area in cfg.selected_areas(area)? {
        let value = deliver::export_json(cfg, area, &db, &day)?;
        let dir = cfg.root.join("output").join(area.id()).join(&day);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("export.json");
        std::fs::write(&path, serde_json::to_string_pretty(&value)?)?;
        println!(
            "{}: {} item(s) → {}",
            area.id(),
            value["count"],
            path.display()
        );
    }
    Ok(())
}

/// `run`: fetch → evaluate → facts → write → verify → publish (+ weekly roster check), per area (ADR 019).
fn run_pipeline(cfg: &Config, area: Option<&str>, dry_run: bool) -> Result<()> {
    use pipeline::StageResult;
    let areas = cfg.selected_areas(area)?;
    let today = jiff::ZonedDateTime::now().date();
    let db = db::Db::open(&cfg.root.join(DB_PATH))?;
    let ollama = llm::Llm::new(&cfg.global)?;
    // The timer fires as soon as the machine is on, before the network or Ollama are up (ADR 035).
    let ollama_up = !dry_run
        && tokio::runtime::Runtime::new()?.block_on(async {
            use pipeline::{STARTUP_POLL as POLL, STARTUP_WAIT as WAIT, wait_until};
            let urls: Vec<String> = areas
                .iter()
                .flat_map(|a| &a.sources)
                .filter(|s| s.active)
                .map(|s| s.url.clone())
                .collect();
            if !urls.is_empty() {
                // Without network the run goes on: the pending work of earlier runs needs only Ollama.
                let probe = async || pipeline::any_host_reachable(&urls).await;
                wait_until("Network", WAIT, POLL, probe).await;
            }
            wait_until("Ollama", WAIT, POLL, async || ollama.ping().await).await
        });
    // Skipped LLM stages are pending work: exit with an error so that systemd tries again.
    let mut failed = !dry_run && !ollama_up;

    // Start progress tracking
    if !dry_run {
        progress::start(areas.first().map(|a| a.id()).unwrap_or("unknown"));
    }

    println!(
        "# newsroom run {today}{}",
        if dry_run { " (dry run)" } else { "" }
    );
    for area in areas {
        let id = area.id();
        let roster_due = area.settings.kb.roster_check.is_some()
            && pipeline::roster_check_due(pipeline::last_roster_report(&cfg.root, id), today);
        let mut stages = Vec::new();
        if dry_run {
            println!(
                "\n- {id}: would run {}fetch, evaluate, facts, write, verify, {}publish{}",
                area.settings
                    .general
                    .first_pass
                    .map_or_else(String::new, |k| format!("a first pass for {k:?}, then ")),
                if area.settings.youtube.is_some() {
                    "videos, "
                } else {
                    ""
                },
                if roster_due { ", rosters" } else { "" }
            );
        } else {
            println!("\n# Area {id}");

            // First pass (ADR 034): only the stories of one source kind, up to publish; the full pass below
            // fetches again, so what was not there yet (a late game) is picked up.
            if let Some(kind) = area.settings.general.first_pass.filter(|_| ollama_up) {
                println!("\n## First pass: {kind:?}");
                type Step<'a> = (&'static str, &'static str, &'a dyn Fn() -> Result<()>);
                let steps: [Step; 6] = [
                    ("first pass: fetch", "fetch", &|| fetch_store(cfg, Some(id))),
                    ("first pass: evaluate", "evaluate", &|| {
                        evaluate(cfg, Some(id), None, Some(kind))
                    }),
                    ("first pass: facts", "facts", &|| {
                        build_facts(cfg, Some(id), None, None)
                    }),
                    ("first pass: write", "write", &|| {
                        write_drafts(cfg, Some(id), None, None)
                    }),
                    ("first pass: verify", "verify", &|| {
                        verify(cfg, Some(id), false, None, false, false, None)
                    }),
                    ("first pass: publish", "publish", &|| {
                        // Chronicles go out with their video; without a key or on error they go without it.
                        if let Err(e) = videos_of(cfg, area, &db, today) {
                            println!("Videos: failed ({e:#}), retried in the full pass.");
                        }
                        output::publish(&cfg.root, &db, id).map(|_| ())
                    }),
                ];
                for (name, shown, step) in steps {
                    progress::update_stage(id, shown, progress::StageStatus::Running);
                    stages.push(StageResult::from(name, step()));
                }
                println!("\n## Full pass");
                progress::start(id);
            }

            // Fetch stage
            progress::update_stage(id, "fetch", progress::StageStatus::Running);
            let fetch_result = fetch_store(cfg, Some(id));
            stages.push(StageResult::from("fetch", fetch_result));
            progress::update_stage(
                id,
                "fetch",
                if stages.last().unwrap().failed() {
                    progress::StageStatus::Failed
                } else {
                    progress::StageStatus::Completed
                },
            );

            let llm: [(&'static str, &dyn Fn() -> Result<()>); 4] = [
                ("evaluate", &|| evaluate(cfg, Some(id), None, None)),
                ("facts", &|| build_facts(cfg, Some(id), None, None)),
                ("write", &|| write_drafts(cfg, Some(id), None, None)),
                ("verify", &|| {
                    verify(cfg, Some(id), false, None, false, false, None)
                }),
            ];
            for (name, stage) in llm {
                if ollama_up {
                    progress::update_stage(id, name, progress::StageStatus::Running);
                    let result = stage();
                    stages.push(StageResult::from(name, result));
                    progress::update_stage(
                        id,
                        name,
                        if stages.last().unwrap().failed() {
                            progress::StageStatus::Failed
                        } else {
                            progress::StageStatus::Completed
                        },
                    );
                } else {
                    stages.push(StageResult::skipped(name, "Ollama not reachable"));
                    progress::update_stage(id, name, progress::StageStatus::Skipped);
                }
            }

            // Videos stage (ADR 033): official channel uploads matched to the stories, before publish/export.
            if area.settings.youtube.is_some() {
                progress::update_stage(id, "videos", progress::StageStatus::Running);
                let result = videos_of(cfg, area, &db, today);
                stages.push(match result {
                    Ok(None) => {
                        StageResult::skipped("videos", &format!("{} not set", youtube::KEY_VAR))
                    }
                    other => StageResult::from("videos", other.map(|_| ())),
                });
                progress::update_stage(
                    id,
                    "videos",
                    match stages.last().unwrap() {
                        s if s.failed() => progress::StageStatus::Failed,
                        s if matches!(s.outcome, pipeline::Outcome::Skipped(_)) => {
                            progress::StageStatus::Skipped
                        }
                        _ => progress::StageStatus::Completed,
                    },
                );
            }

            // Publish stage
            progress::update_stage(id, "publish", progress::StageStatus::Running);
            let publish_result = output::publish(&cfg.root, &db, id).map(|p| {
                println!(
                    "Publish: {} ready, {} needs_review, {} pending, {} stale copies removed.",
                    p.ready, p.needs_review, p.pending, p.removed
                );
            });
            stages.push(StageResult::from("publish", publish_result));
            progress::update_stage(
                id,
                "publish",
                if stages.last().unwrap().failed() {
                    progress::StageStatus::Failed
                } else {
                    progress::StageStatus::Completed
                },
            );

            // Rosters stage (optional)
            if roster_due {
                progress::update_stage(id, "rosters", progress::StageStatus::Running);
                let rosters_result = kb_check_rosters(cfg, id);
                stages.push(StageResult::from("rosters", rosters_result));
                progress::update_stage(
                    id,
                    "rosters",
                    if stages.last().unwrap().failed() {
                        progress::StageStatus::Failed
                    } else {
                        progress::StageStatus::Completed
                    },
                );
            }
        }
        failed |= stages.iter().any(StageResult::failed);
        let summary = pipeline::render_area_summary(
            id,
            &stages,
            &db.state_counts(id)?,
            &db.draft_counts(id)?,
        );
        println!("\n{summary}");
    }

    // Finish progress tracking
    if !dry_run {
        progress::finish();
    }

    if failed {
        bail!("one or more stages failed (see summary above; a re-run resumes the pending work)");
    }
    Ok(())
}

/// The videos stage for one area, printed; `Ok(None)` = skipped (no `[youtube]` or no key).
fn videos_of(
    cfg: &Config,
    area: &config::Area,
    db: &db::Db,
    today: jiff::civil::Date,
) -> Result<Option<youtube::Report>> {
    let report = youtube::run(cfg, area, db, today)?;
    match &report {
        Some(r) => println!(
            "Videos: {} uploads from {}/{} channels, {} stories checked, {} videos linked, {} links removed (not playable for the readers), {} searches.",
            r.uploads,
            r.channels - r.channels_failed,
            r.channels,
            r.stories,
            r.linked,
            r.unlinked,
            r.searches
        ),
        None => println!(
            "Videos: skipped ({}).",
            if area.settings.youtube.is_none() {
                "no [youtube] in the area"
            } else {
                "YOUTUBE_API_KEY not set"
            }
        ),
    }
    Ok(report)
}

fn match_videos(cfg: &Config, area: Option<&str>) -> Result<()> {
    let db = db::Db::open(&cfg.root.join(DB_PATH))?;
    let today = jiff::ZonedDateTime::now().date();
    for area in cfg.selected_areas(area)? {
        println!("# Area {}", area.id());
        videos_of(cfg, area, &db, today)?;
    }
    Ok(())
}

fn kb_proposals(cfg: &Config, area: Option<&str>) -> Result<()> {
    for area in cfg.selected_areas(area)? {
        let dir = cfg.root.join("kb/_proposals").join(area.id());
        let mut files: Vec<_> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".md"))
            .collect();
        files.sort_by(|a, b| b.cmp(a));
        println!(
            "# Area {}: {} report(s) in {}",
            area.id(),
            files.len(),
            dir.display()
        );
        for f in files {
            println!("- {f}");
        }
    }
    Ok(())
}
