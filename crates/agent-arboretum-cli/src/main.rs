use agent_arboretum_core::{Provider, Store};
use agent_arboretum_indexer::{collect_jsonl, detect_provider, initial_scan, ScanProgress};
use agent_arboretum_providers::{parse_claude_file, parse_codex_file};
use anyhow::Result;
use chrono::TimeZone;
use clap::{Parser, Subcommand};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

#[derive(Parser, Debug)]
#[command(name = "arbor", version, about = "Agent Arboretum CLI")]
struct Cli {
    #[arg(long, global = true, default_value = ".agent-arboretum/cache.db")]
    db: PathBuf,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Parse files / directories into the cache.
    Index {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Walk the default Codex + Claude log roots.
    IndexAll {
        #[arg(long, default_value = "~/.codex/sessions")]
        codex_root: String,
        #[arg(long, default_value = "~/.claude/projects")]
        claude_root: String,
    },
    Stats,
    ListSessions {
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long)]
        provider: Option<String>,
    },
    Graph {
        session_id: String,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    let store = Store::open(&cli.db).await?;

    match cli.cmd {
        Cmd::Index { paths, dry_run } => {
            if dry_run {
                dry_run_parse(&paths).await?;
            } else {
                scan(&store, &paths).await?;
            }
        }
        Cmd::IndexAll {
            codex_root,
            claude_root,
        } => {
            let roots: Vec<PathBuf> = [&codex_root, &claude_root]
                .into_iter()
                .filter_map(|p| {
                    let pb = PathBuf::from(expand_tilde(p));
                    if pb.exists() {
                        Some(pb)
                    } else {
                        eprintln!("warn: skipping missing path {}", p);
                        None
                    }
                })
                .collect();
            scan(&store, &roots).await?;
        }
        Cmd::Stats => print_stats(&store).await?,
        Cmd::ListSessions { limit, provider } => {
            list_sessions(&store, limit, provider.as_deref()).await?
        }
        Cmd::Graph { session_id } => print_graph(&store, &session_id).await?,
    }
    Ok(())
}

async fn scan(store: &Store, roots: &[PathBuf]) -> Result<()> {
    let total = collect_jsonl(roots).len();
    println!("scanning {total} files…");
    let started = Instant::now();
    let mut last_print = 0usize;
    let result = initial_scan(store, roots, |p: ScanProgress| {
        if p.done == p.total || p.done.saturating_sub(last_print) >= 50 {
            last_print = p.done;
            println!("[{:>5}/{}]  {}", p.done, p.total, p.current.display());
        }
    })
    .await?;
    let elapsed = started.elapsed();
    let (peak, cur) = read_self_rss().unwrap_or((0, 0));
    println!();
    println!(
        "done: indexed={} unchanged={} failed={} codex_forks={} pending_resolved={}",
        result.indexed,
        result.unchanged,
        result.failed,
        result.codex_forks_resolved,
        result.pending_resolved,
    );
    println!(
        "total: {:.2}s   memory: peak={:.1}MB current={:.1}MB",
        elapsed.as_secs_f64(),
        peak as f64 / 1024.0,
        cur as f64 / 1024.0,
    );
    Ok(())
}

async fn dry_run_parse(paths: &[PathBuf]) -> Result<()> {
    let files = collect_jsonl(paths);
    println!("dry-run: {} files", files.len());
    let started = Instant::now();
    let mut total_lines = 0u64;
    let mut total_turns = 0u64;
    for (i, path) in files.iter().enumerate() {
        let t = Instant::now();
        let (lines, turns) = match detect_provider(path) {
            Some(Provider::Codex) => {
                let p = path.clone();
                let out = tokio::task::spawn_blocking(move || parse_codex_file(&p, 0)).await??;
                (out.lines_seen, out.node_count)
            }
            Some(Provider::Claude) => {
                let p = path.clone();
                let out = tokio::task::spawn_blocking(move || parse_claude_file(&p, 0)).await??;
                (out.lines_seen, out.node_count)
            }
            None => continue,
        };
        total_lines += lines;
        total_turns += turns;
        let size = std::fs::metadata(path).ok().map(|m| m.len()).unwrap_or(0);
        println!(
            "[{:>3}/{}] {:>6.1}MB {:>5.2}s  lines={:>6} turns={:>4}  {}",
            i + 1,
            files.len(),
            size as f64 / (1024.0 * 1024.0),
            t.elapsed().as_secs_f64(),
            lines,
            turns,
            path.display(),
        );
    }
    let (peak, _) = read_self_rss().unwrap_or((0, 0));
    println!(
        "\ndone: {} files in {:.2}s  lines={} turns={} peak={:.1}MB",
        files.len(),
        started.elapsed().as_secs_f64(),
        total_lines,
        total_turns,
        peak as f64 / 1024.0,
    );
    Ok(())
}

async fn print_stats(store: &Store) -> Result<()> {
    let s = store.stats().await?;
    println!(
        "files={} sessions={} nodes={} edges={} orphans={}",
        s.files, s.sessions, s.nodes, s.edges, s.orphans
    );
    Ok(())
}

async fn list_sessions(
    store: &Store,
    limit: usize,
    provider_filter: Option<&str>,
) -> Result<()> {
    let sessions = store.list_sessions().await?;
    let mut shown = 0;
    for s in sessions {
        if let Some(p) = provider_filter {
            if s.provider != p {
                continue;
            }
        }
        let ts = s
            .last_ts
            .or(s.first_ts)
            .and_then(|ms| chrono::Utc.timestamp_millis_opt(ms).single())
            .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_else(|| "-".into());
        let title = truncate(&s.display_title(), 70);
        println!(
            "{} {:7} {:>4} turns  {}  {}",
            ts,
            s.provider,
            s.node_count,
            &s.session_id[..8.min(s.session_id.len())],
            title,
        );
        shown += 1;
        if shown >= limit {
            break;
        }
    }
    Ok(())
}

async fn print_graph(store: &Store, session_id: &str) -> Result<()> {
    let nodes = store.session_nodes(session_id).await?;
    if nodes.is_empty() {
        println!("(no nodes for session {session_id})");
        return Ok(());
    }
    let mut children: HashMap<String, Vec<&agent_arboretum_core::NodeRow>> = HashMap::new();
    let mut roots: Vec<&agent_arboretum_core::NodeRow> = Vec::new();
    for n in &nodes {
        match n.parent_id.as_deref() {
            Some(p) => children.entry(p.to_string()).or_default().push(n),
            None => roots.push(n),
        }
    }
    fn print_tree(
        n: &agent_arboretum_core::NodeRow,
        depth: usize,
        children: &HashMap<String, Vec<&agent_arboretum_core::NodeRow>>,
    ) {
        let indent = "  ".repeat(depth);
        let badge = match n.kind.as_str() {
            "compact_boundary" => " [compact]",
            "rollback_marker" => " [rollback]",
            _ => "",
        };
        let side = if n.is_sidechain { " {side}" } else { "" };
        println!(
            "{}- #{:<3} {}{}{}  {}",
            indent,
            n.seq,
            &n.id[..n.id.len().min(40)],
            badge,
            side,
            truncate(&n.title, 70),
        );
        if let Some(kids) = children.get(&n.id) {
            for c in kids {
                print_tree(c, depth + 1, children);
            }
        }
    }
    for r in &roots {
        print_tree(r, 0, &children);
    }
    Ok(())
}

fn read_self_rss() -> Option<(u64, u64)> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    let mut peak = None;
    let mut cur = None;
    for line in s.lines() {
        if let Some(rest) = line.strip_prefix("VmHWM:") {
            peak = rest.split_whitespace().next().and_then(|s| s.parse().ok());
        } else if let Some(rest) = line.strip_prefix("VmRSS:") {
            cur = rest.split_whitespace().next().and_then(|s| s.parse().ok());
        }
    }
    Some((peak?, cur?))
}

fn expand_tilde(s: &str) -> String {
    if let Some(rest) = s.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return format!("{}/{}", PathBuf::from(home).display(), rest);
        }
    }
    s.to_string()
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}
