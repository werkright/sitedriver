//! sitedriver runs site flows: TypeScript functions against a host SDK (`ctx`), declared by a manifest. Every effect
//! is a host call, so the engine records, replays and guards all of them. This crate holds the manifest format, the
//! SDK argument types and the checks.

pub mod check;
pub mod helpers;
pub mod journal;
pub mod runtime;
pub mod spec;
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
