use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "sitedriver", about = "Site flows defined as data")]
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
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Schema => println!("{}", serde_json::to_string_pretty(&sitedriver::schema())?),
        Cmd::Check { files } => {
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
        }
    }
    Ok(())
}
