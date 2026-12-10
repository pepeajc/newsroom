//! `newsroom` CLI entry point. Design: docs/PLAN.md. Current status: docs/STATUS.md.

mod config;
mod db;
mod dedup;
mod editor;
mod facts;
mod fetcher;
mod kb;
mod kb_import;
mod kb_rosters;
mod kfacts;
mod ollama;
mod prefilter;
mod verifier;
mod verifier_b;
mod writer;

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
    },
    /// Download approved articles and build their fact sheets (ADR 014).
    Facts {
        #[arg(long)]
        area: Option<String>,
        /// Process at most this many stories.
        #[arg(long)]
        limit: Option<usize>,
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
        /// Deterministic checks only (no Ollama, nothing stored).
        #[arg(long)]
        no_llm: bool,
        /// Run the checks on labelled trap drafts (TOML), no DB access.
        #[arg(long)]
        labelled: Option<PathBuf>,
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
        Command::Run { .. } => not_yet(8),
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
            let ollama = ollama::Ollama::new(&cfg.global.ollama)?;
            tokio::runtime::Runtime::new()?
                .block_on(editor::eval_labelled(&cfg, area, &ollama, &file))
        }
        Command::Evaluate {
            labelled: Some(_), ..
        } => bail!("--labelled requires --area"),
        Command::Evaluate { area, limit, .. } => evaluate(&cfg, area.as_deref(), limit),
        Command::Facts { area, limit } => build_facts(&cfg, area.as_deref(), limit),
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
            ..
        } => {
            let area = cfg.area(&area)?;
            let ollama = if no_llm {
                None
            } else {
                Some(ollama::Ollama::new(&cfg.global.ollama)?)
            };
            tokio::runtime::Runtime::new()?.block_on(verifier::eval_labelled(
                &cfg,
                area,
                ollama.as_ref(),
                &file,
            ))
        }
        Command::Verify {
            labelled: Some(_), ..
        } => bail!("--labelled requires --area"),
        Command::Verify {
            area, all, no_llm, ..
        } => {
            let db = db::Db::open(&cfg.root.join(DB_PATH))?;
            let ollama = if no_llm {
                None
            } else {
                Some(ollama::Ollama::new(&cfg.global.ollama)?)
            };
            let runtime = tokio::runtime::Runtime::new()?;
            for area in cfg.selected_areas(area.as_deref())? {
                println!("# Area {}", area.id());
                runtime.block_on(verifier::run(&cfg, area, &db, ollama.as_ref(), all))?;
            }
            Ok(())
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
        Command::Kb { .. } => not_yet(5),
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
const DB_PATH: &str = "data/news.db";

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
                match db.store_item(area.id(), item, tagger.as_ref())? {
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
    let ollama = ollama::Ollama::new(&cfg.global.ollama)?;
    let db = db::Db::open(&cfg.root.join(DB_PATH))?;
    let runtime = tokio::runtime::Runtime::new()?;
    for area in areas {
        println!("# Area {}", area.id());
        runtime.block_on(writer::run(cfg, area, &db, &ollama, writer, limit))?;
    }
    Ok(())
}

fn evaluate(cfg: &Config, area: Option<&str>, limit: Option<usize>) -> Result<()> {
    let areas = cfg.selected_areas(area)?;
    let ollama = ollama::Ollama::new(&cfg.global.ollama)?;
    let mut db = db::Db::open(&cfg.root.join(DB_PATH))?;
    let runtime = tokio::runtime::Runtime::new()?;
    for area in areas {
        println!("# Area {}", area.id());
        runtime.block_on(editor::run(cfg, area, &mut db, &ollama, limit))?;
    }
    Ok(())
}

fn build_facts(cfg: &Config, area: Option<&str>, limit: Option<usize>) -> Result<()> {
    let areas = cfg.selected_areas(area)?;
    let ollama = ollama::Ollama::new(&cfg.global.ollama)?;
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

fn not_yet(phase: u8) -> Result<()> {
    bail!("not implemented yet (planned for Phase {phase}, see docs/PLAN.md §10)")
}
