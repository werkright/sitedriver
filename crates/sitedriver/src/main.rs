use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use sitedriver::runner::{self, RunOptions};
use sitedriver::runtime::{Browser, Tidy};
use std::path::PathBuf;
use std::rc::Rc;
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
    /// Print a flow file as the JavaScript the sandbox runs (types stripped, exports as CommonJS).
    Js { file: PathBuf },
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

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Schema => println!("{}", serde_json::to_string_pretty(&sitedriver::schema())?),
        Cmd::Check { files } => check(files)?,
        Cmd::Js { file } => print!("{}", sitedriver::ts::load(&file)?),
        Cmd::Run { site, flow, tenants, limit, input, known, out, journal, replay } => {
            let opts = RunOptions { site, flow, tenants, limit, input, known, out, journal, replay };
            let summary = runner::run(&opts, Rc::new(Tidy), browser()).await?;
            if summary.failed > 0 {
                std::process::exit(1);
            }
        }
    }
    Ok(())
}

#[cfg(feature = "chrome")]
fn browser() -> Option<Rc<dyn Browser>> {
    Some(Rc::new(sitedriver::chrome::Chrome::default()))
}

#[cfg(not(feature = "chrome"))]
fn browser() -> Option<Rc<dyn Browser>> {
    None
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

