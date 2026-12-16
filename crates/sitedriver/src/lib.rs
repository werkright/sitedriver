//! sitedriver runs site flows: TypeScript functions against a host SDK (`ctx`), declared by a manifest. Every effect
//! is a host call, so the engine records, replays and guards all of them. This crate holds the manifest format, the
//! SDK argument types, the checks, the sandboxed runtime and a file based runner. Record types and the browser are
//! traits, so the embedding app brings its own record rules and, with feature `chrome`, a launched Chrome.

pub mod check;
#[cfg(feature = "chrome")]
pub mod chrome;
pub mod helpers;
pub mod journal;
pub mod runner;
pub mod runtime;
pub mod spec;
pub mod ts;
pub mod xml;

pub use check::{Problem, check};
pub use spec::{FORMAT, Manifest};

/// Parse a manifest (`site.yml`).
pub fn parse(yaml: &str) -> anyhow::Result<Manifest> {
    Ok(serde_yaml_ng::from_str(yaml)?)
}

/// The JSON Schema of the manifest, generated from the types so it can never drift from them.
pub fn schema() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(Manifest)).unwrap_or_default()
}
