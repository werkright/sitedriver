//! Running a manifest's flow from files: tenants, inputs, known ids, NDJSON output, journals and replay.

use crate::journal::{Entry, Journaling};
use crate::runtime::{self, Browser, Host, Limits, Pacer, Records, Shared};
use crate::spec::Manifest;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

/// A recorded run: enough to replay it offline.
#[derive(Serialize, Deserialize)]
pub struct JournalFile {
    pub flow: String,
    pub arg: Value,
    pub entries: Vec<Entry>,
}

/// An honest client name. Claiming Chrome over a TLS handshake that is not Chrome's gets flagged by Cloudflare,
/// sites that need a real browser go through `ctx.goto`.
pub const USER_AGENT: &str = concat!("sitedriver/", env!("CARGO_PKG_VERSION"), " (+https://github.com/werkright/sitedriver)");

/// What to run: a manifest, its flow and where the arguments come from. Also the CLI arguments of every binary that runs flows.
#[derive(Debug, Clone, Default, clap::Args)]
pub struct RunOptions {
    /// The site manifest.
    pub site: PathBuf,
    /// Flow to run, ignored with --replay (the journal names its flow).
    #[arg(long, default_value = "collect")]
    pub flow: String,
    /// Tenants file instead of the one the manifest names.
    #[arg(long)]
    pub tenants: Option<PathBuf>,
    /// Run only the first N tenants.
    #[arg(long)]
    pub limit: Option<usize>,
    /// Inputs as JSON for flows without tenants.
    #[arg(long)]
    pub input: Option<String>,
    /// NDJSON output of an earlier run: its job and keep ids count as known per scope.
    #[arg(long)]
    pub known: Option<PathBuf>,
    /// Records as NDJSON, stdout when missing.
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// Write one journal per run into this directory.
    #[arg(long)]
    pub journal: Option<PathBuf>,
    /// Replay this journal offline instead of running live.
    #[arg(long)]
    pub replay: Option<PathBuf>,
    /// Run live up to the flow's final step and stop there, the approved values are in the journal.
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Summary {
    pub runs: usize,
    pub records: usize,
    pub gone: usize,
    pub failed: usize,
}

/// A loaded site flow: its manifest, the flow code and the limits, ready to run once per scope.
pub struct Site {
    pub manifest: Manifest,
    pub dir: PathBuf,
    pub flow: String,
    code: String,
    limits: Limits,
}

impl Site {
    pub fn load(site: &Path, flow: &str) -> Result<Self> {
        let manifest = crate::parse(&std::fs::read_to_string(site).with_context(|| site.display().to_string())?)?;
        let dir = site.parent().unwrap_or(Path::new(".")).to_path_buf();
        let decl = manifest.flows.get(flow).with_context(|| format!("flow {flow} is not declared in {}", site.display()))?;
        let code = crate::ts::load(&dir.join(&decl.file))?;
        let mut limits = Limits::default();
        if let Some(secs) = manifest.limits.as_ref().and_then(|l| l.run_seconds) {
            limits.time = std::time::Duration::from_secs(secs.into());
        }
        if let Some(mb) = manifest.limits.as_ref().and_then(|l| l.memory_mb) {
            limits.memory_bytes = (mb as usize) << 20;
        }
        Ok(Self { manifest, dir, flow: flow.to_string(), code, limits })
    }

    /// One `(scope, argument)` per tenant when the manifest has tenants, else one run named `input` with `input`.
    pub fn scopes(&self, tenants: Option<&Path>, limit: Option<usize>, input: Value) -> Result<Vec<(String, Value)>> {
        let Some(t) = &self.manifest.tenants else { return Ok(vec![("input".into(), input)]) };
        let file = tenants.map_or_else(|| self.dir.join(&t.file), Path::to_path_buf);
        let data: Value = serde_json::from_str(&std::fs::read_to_string(&file).with_context(|| file.display().to_string())?)?;
        let list = data.get("companies").and_then(Value::as_array).cloned().or_else(|| data.as_array().cloned()).unwrap_or_default();
        Ok(list
            .into_iter()
            .filter(|c| t.filter.iter().all(|(k, v)| c.get(k).and_then(Value::as_str) == Some(v.as_str())))
            .filter_map(|c| Some((c.get("slug")?.as_str()?.to_string(), c)))
            .take(limit.unwrap_or(usize::MAX))
            .collect())
    }

    /// The client, pacing, record rules, browser and auth every run of this site shares.
    pub fn shared(&self, records: Rc<dyn Records>, browser: Option<Rc<dyn Browser>>) -> Result<Rc<Shared>> {
        let mut builder = reqwest::Client::builder().user_agent(USER_AGENT).timeout(std::time::Duration::from_secs(30)).gzip(true);
        // A site behind a country check runs through its named exit, never directly when the exit is missing.
        if let Some(exit) = self.manifest.network.as_ref().and_then(|n| n.exit.as_deref()) {
            let var = format!("SITEDRIVER_EXIT_{}", exit.to_uppercase());
            let proxy = std::env::var(&var).with_context(|| format!("the site needs the exit {exit}, set {var}"))?;
            builder = builder.proxy(reqwest::Proxy::all(&proxy).with_context(|| format!("{var} is no proxy URL"))?);
        }
        let client = builder.build()?;
        Ok(Rc::new(Shared {
            client,
            pacer: Pacer::new(self.manifest.limits.as_ref().and_then(|l| l.requests_per_minute)),
            base_url: self.manifest.urls.get("home").cloned(),
            records,
            browser,
            auth: self.manifest.auth.clone(),
        }))
    }

    /// Runs the flow for one scope, live or (with `replay`) against a journal.
    pub async fn run(&self, shared: &Rc<Shared>, arg: &Value, known: HashSet<String>, journaling: Journaling) -> Result<runtime::Outcome> {
        self.run_on(Host::new(shared.clone(), known, journaling), arg).await
    }

    /// Runs the flow on a host the caller keeps, so it can take records while the run goes on.
    pub async fn run_on(&self, host: Rc<Host>, arg: &Value) -> Result<runtime::Outcome> {
        runtime::run(&self.code, &self.flow, arg, host, &self.limits).await
    }
}

/// Runs a flow once per tenant (or once with the inputs, or as a replay), writes records as NDJSON and journals.
pub async fn run(opts: &RunOptions, records_rules: Rc<dyn Records>, browser: Option<Rc<dyn Browser>>) -> Result<Summary> {
    let RunOptions { site, flow, tenants, limit, input, known, out, journal: journal_dir, replay, dry_run } = opts.clone();
    let recorded: Option<JournalFile> = match &replay {
        Some(p) => Some(serde_json::from_str(&std::fs::read_to_string(p).with_context(|| p.display().to_string())?)?),
        None => None,
    };
    let flow = recorded.as_ref().map_or(flow, |r| r.flow.clone());
    let spec = Site::load(&site, &flow)?;
    let args = match &recorded {
        Some(r) => vec![("replay".to_string(), r.arg.clone())],
        None => spec.scopes(tenants.as_deref(), limit, input.as_deref().map(serde_json::from_str).transpose()?.unwrap_or(json!({})))?,
    };
    let mut known_ids: HashMap<String, HashSet<String>> = HashMap::new();
    if let Some(p) = &known {
        for line in std::fs::read_to_string(p).with_context(|| p.display().to_string())?.lines() {
            let v: Value = serde_json::from_str(line)?;
            if let (Some(scope), Some(id)) = (v["scope"].as_str(), v["record"]["external_id"].as_str()) {
                known_ids.entry(scope.to_string()).or_default().insert(id.to_string());
            }
        }
    }
    let shared = spec.shared(records_rules, browser)?;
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
        let journaling = match (&recorded, &journal_dir) {
            (Some(r), _) => Journaling::Replay(r.entries.clone()),
            (None, Some(_)) => Journaling::Record,
            (None, None) => Journaling::Off,
        };
        let host = Host::new(shared.clone(), known_ids.remove(scope).unwrap_or_default(), journaling);
        host.set_dry_run(dry_run);
        host.set_main_world(spec.manifest.flows.get(&spec.flow).is_some_and(|f| f.main_world));
        if recorded.is_none() {
            host.set_human(Rc::new(Terminal));
        }
        let outcome = spec.run_on(host, arg).await?;
        for (kind, record) in &outcome.records {
            writeln!(sink, "{}", json!({ "scope": scope, "type": kind, "record": record }))?;
        }
        records += outcome.records.len();
        match &outcome.result {
            Err(f) if f.is_gone() => gone += 1,
            Err(f) if f.kind == "DryRun" => eprintln!("{scope}: dry run stopped before the final step"),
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
    if let Some(b) = &shared.browser {
        b.close().await;
    }
    eprintln!("{} runs, {records} records, {gone} gone, {failed} failed, {:.1}s", args.len(), started.elapsed().as_secs_f32());
    Ok(Summary { runs: args.len(), records, gone, failed })
}

/// The person at the terminal: handoffs wait for Enter, approvals print the values and ask.
struct Terminal;

impl Terminal {
    async fn line(prompt: String, timeout: std::time::Duration) -> Result<String, String> {
        eprint!("{prompt}");
        let read = tokio::task::spawn_blocking(|| {
            let mut line = String::new();
            std::io::stdin().read_line(&mut line).map(|_| line)
        });
        match tokio::time::timeout(timeout, read).await {
            Ok(Ok(Ok(line))) => Ok(line.trim().to_string()),
            Ok(_) => Err("no answer on the terminal".into()),
            Err(_) => Err(format!("no answer within {}s", timeout.as_secs())),
        }
    }
}

impl runtime::Human for Terminal {
    fn handoff<'a>(&'a self, kind: &'a str, message: &'a str, timeout: std::time::Duration) -> runtime::LocalFuture<'a, Result<(), String>> {
        Box::pin(async move {
            Self::line(format!("\n[{kind}] {message}\nPress Enter when done: "), timeout).await.map(|_| ())
        })
    }

    fn approve<'a>(&'a self, fields: &'a Value, screenshot: Option<&'a str>) -> runtime::LocalFuture<'a, Result<bool, String>> {
        Box::pin(async move {
            eprintln!("\nApprove these values:\n{}", serde_json::to_string_pretty(fields).unwrap_or_default());
            if let Some(png) = screenshot.and_then(|s| base64_decode(s)) {
                let path = std::env::temp_dir().join(format!("sitedriver-approve-{}.png", std::process::id()));
                if std::fs::write(&path, png).is_ok() {
                    eprintln!("Screenshot: {}", path.display());
                }
            }
            let answer = Self::line("Approve? [y/N] ".into(), std::time::Duration::from_secs(900)).await?;
            Ok(matches!(answer.as_str(), "y" | "Y" | "yes"))
        })
    }
}

/// Standard base64, for the approval screenshot.
fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let table = |c: u8| -> Option<u8> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        })
    };
    let clean: Vec<u8> = s.bytes().filter(|c| *c != b'=' && !c.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks(4) {
        let v: Vec<u8> = chunk.iter().map(|c| table(*c)).collect::<Option<_>>()?;
        let n = v.iter().fold(0u32, |acc, x| (acc << 6) | u32::from(*x)) << (6 * (4 - v.len()));
        let bytes = n.to_be_bytes();
        out.extend_from_slice(&bytes[1..v.len()]);
    }
    Some(out)
}

fn sanitize(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}
