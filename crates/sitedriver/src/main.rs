use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sitedriver::journal::Entry;
use sitedriver::runtime::{self, Host, Limits, Pacer, Shared};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Parser)]
#[command(name = "sitedriver", about = "Site flows: a manifest plus TypeScript functions against a host SDK")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Print the JSON Schema of the site manifest.
    Schema,
    /// Validate site manifests (site.yml) and their flow files, exits non zero on any error.
    Check { files: Vec<PathBuf> },
    /// Run a flow live, once per tenant when the manifest has tenants, or replay a recorded journal.
    Run {
        /// The site manifest.
        site: PathBuf,
        /// Flow to run, ignored with --replay.
        #[arg(long, default_value = "collect")]
        flow: String,
        /// Tenants file instead of the one the manifest names.
        #[arg(long)]
        tenants: Option<PathBuf>,
        /// Run only the first N tenants.
        #[arg(long)]
        limit: Option<usize>,
        /// Inputs as JSON for flows without tenants.
        #[arg(long)]
        input: Option<String>,
        /// NDJSON output of an earlier run: its job and keep ids count as known per scope.
        #[arg(long)]
        known: Option<PathBuf>,
        /// Records as NDJSON, stdout when missing.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Write one journal per run into this directory.
        #[arg(long)]
        journal: Option<PathBuf>,
        /// Replay this journal offline instead of running live.
        #[arg(long)]
        replay: Option<PathBuf>,
    },
}

/// A recorded run: enough to replay it offline.
#[derive(Serialize, Deserialize)]
struct JournalFile {
    flow: String,
    arg: Value,
    entries: Vec<Entry>,
}

/// An honest client name. Claiming Chrome over a TLS handshake that is not Chrome's gets flagged by Cloudflare,
/// sites that need a real browser go through `ctx.goto`.
const USER_AGENT: &str = concat!("sitedriver/", env!("CARGO_PKG_VERSION"), " (+https://github.com/werkright/sitedriver)");

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Schema => println!("{}", serde_json::to_string_pretty(&sitedriver::schema())?),
        Cmd::Check { files } => check(files)?,
        Cmd::Run { site, flow, tenants, limit, input, known, out, journal, replay } => run(&site, flow, tenants, limit, input, known, out, journal, replay).await?,
    }
    Ok(())
}

fn check(files: Vec<PathBuf>) -> Result<()> {
    let mut failed = false;
    for path in files {
        let text = std::fs::read_to_string(&path).with_context(|| path.display().to_string())?;
        let problems = match sitedriver::parse(&text) {
            Ok(spec) => sitedriver::check(&spec, path.parent()),
            Err(e) => vec![sitedriver::Problem { path: "file".into(), message: e.to_string(), warning: false }],
        };
        for p in &problems {
            println!("{} {} {}: {}", path.display(), if p.warning { "warning" } else { "error" }, p.path, p.message);
        }
        failed |= problems.iter().any(|p| !p.warning);
        if problems.is_empty() {
            println!("{} ok", path.display());
        }
    }
    if failed {
        std::process::exit(1);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn run(
    site: &Path,
    flow: String,
    tenants: Option<PathBuf>,
    limit: Option<usize>,
    input: Option<String>,
    known: Option<PathBuf>,
    out: Option<PathBuf>,
    journal_dir: Option<PathBuf>,
    replay: Option<PathBuf>,
) -> Result<()> {
    let manifest = sitedriver::parse(&std::fs::read_to_string(site).with_context(|| site.display().to_string())?)?;
    let dir = site.parent().unwrap_or(Path::new("."));
    let recorded: Option<JournalFile> = match &replay {
        Some(p) => Some(serde_json::from_str(&std::fs::read_to_string(p).with_context(|| p.display().to_string())?)?),
        None => None,
    };
    let flow = recorded.as_ref().map_or(flow, |r| r.flow.clone());
    let decl = manifest.flows.get(&flow).with_context(|| format!("flow {flow} is not declared in {}", site.display()))?;
    let code = bundle(&dir.join(&decl.file))?;

    let args: Vec<(String, Value)> = if let Some(r) = &recorded {
        vec![("replay".into(), r.arg.clone())]
    } else if let Some(t) = &manifest.tenants {
        let file = tenants.unwrap_or_else(|| dir.join(&t.file));
        let data: Value = serde_json::from_str(&std::fs::read_to_string(&file).with_context(|| file.display().to_string())?)?;
        let list = data.get("companies").and_then(Value::as_array).cloned().or_else(|| data.as_array().cloned()).unwrap_or_default();
        list.into_iter()
            .filter(|c| t.filter.iter().all(|(k, v)| c.get(k).and_then(Value::as_str) == Some(v.as_str())))
            .filter_map(|c| Some((c.get("slug")?.as_str()?.to_string(), c)))
            .take(limit.unwrap_or(usize::MAX))
            .collect()
    } else {
        vec![("input".into(), input.as_deref().map(serde_json::from_str).transpose()?.unwrap_or(json!({})))]
    };

    let client = reqwest::Client::builder().user_agent(USER_AGENT).timeout(std::time::Duration::from_secs(30)).gzip(true).build()?;
    let mut known_ids: HashMap<String, HashSet<String>> = HashMap::new();
    if let Some(p) = &known {
        for line in std::fs::read_to_string(p).with_context(|| p.display().to_string())?.lines() {
            let v: Value = serde_json::from_str(line)?;
            if let (Some(scope), Some(id)) = (v["scope"].as_str(), v["record"]["external_id"].as_str()) {
                known_ids.entry(scope.to_string()).or_default().insert(id.to_string());
            }
        }
    }
    let mut limits = Limits::default();
    if let Some(secs) = manifest.limits.as_ref().and_then(|l| l.run_seconds) {
        limits.time = std::time::Duration::from_secs(secs.into());
    }
    let shared = Shared::new(client, Pacer::new(manifest.limits.as_ref().and_then(|l| l.requests_per_minute)), manifest.urls.get("home").cloned());
    let mut sink: Box<dyn Write> = match &out {
        Some(p) => Box::new(std::io::BufWriter::new(std::fs::File::create(p)?)),
        None => Box::new(std::io::stdout().lock()),
    };
    if let Some(d) = &journal_dir {
        std::fs::create_dir_all(d)?;
    }
    let started = Instant::now();
    let (mut records, mut gone, mut failed) = (0usize, 0usize, 0usize);
    for (scope, arg) in &args {
        let host = Host::new(shared.clone(), known_ids.remove(scope).unwrap_or_default(), recorded.as_ref().map(|r| r.entries.clone()));
        let outcome = runtime::run(&code, &flow, arg, host, &limits).await?;
        for (kind, record) in &outcome.records {
            writeln!(sink, "{}", json!({ "scope": scope, "type": kind, "record": record }))?;
        }
        records += outcome.records.len();
        match &outcome.result {
            Err(f) if f.is_gone() => gone += 1,
            Err(f) => {
                failed += 1;
                eprintln!("{scope}: {} {}", f.kind, f.message);
            }
            Ok(_) => {}
        }
        if recorded.is_some() && outcome.unused > 0 {
            failed += 1;
            eprintln!("{scope}: replay ended with {} recorded calls never made", outcome.unused);
        }
        if let Some(d) = &journal_dir {
            let file = JournalFile { flow: flow.clone(), arg: arg.clone(), entries: outcome.journal };
            std::fs::write(d.join(format!("{}.journal.json", sanitize(scope))), serde_json::to_vec(&file)?)?;
        }
    }
    sink.flush()?;
    eprintln!("{} runs, {records} records, {gone} gone, {failed} failed, {:.1}s", args.len(), started.elapsed().as_secs_f32());
    if failed > 0 {
        std::process::exit(1);
    }
    Ok(())
}

/// Development convenience: bundle a TypeScript flow to CommonJS with bun. Published specs arrive already bundled.
fn bundle(file: &Path) -> Result<String> {
    if file.extension().is_some_and(|e| e == "js" || e == "cjs") {
        return Ok(std::fs::read_to_string(file)?);
    }
    let out = std::process::Command::new("bun")
        .args(["build", "--format", "cjs", "--target", "browser"])
        .arg(file)
        .output()
        .context("bun is needed to bundle TypeScript flows during development")?;
    if !out.status.success() {
        bail!("bundling {} failed: {}", file.display(), String::from_utf8_lossy(&out.stderr));
    }
    Ok(String::from_utf8(out.stdout)?)
}

fn sanitize(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}
