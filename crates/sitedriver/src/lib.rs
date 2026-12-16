//! sitedriver runs site flows defined as data: HTTP and browser steps, captures, asserts, records and human
//! handoffs, with fixtures for end to end tests. This crate holds the spec format and its checks.

pub mod check;
pub mod spec;

pub use check::{Problem, check};
pub use spec::{FORMAT, SpecFile};

/// Parse a spec file from YAML, the format the specs are written in.
pub fn parse(yaml: &str) -> anyhow::Result<SpecFile> {
    Ok(serde_yaml_ng::from_str(yaml)?)
}

/// The JSON Schema of the format, generated from the types so it can never drift from them.
pub fn schema() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(SpecFile)).unwrap_or_default()
}
