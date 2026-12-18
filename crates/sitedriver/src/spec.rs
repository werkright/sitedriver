//! The site manifest (`site.yml`, format `sitedriver/v1`) and the argument types of the `ctx` host SDK.
//! The JSON Schema for manifests is generated from these types.

use indexmap::IndexMap;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const FORMAT: &str = "sitedriver/v1";

/// One value or a list, so a single selector needs no brackets.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum OneOrMany<T> {
    One(T),
    Many(Vec<T>),
}

impl<T> OneOrMany<T> {
    pub fn as_slice(&self) -> &[T] {
        match self {
            Self::One(x) => std::slice::from_ref(x),
            Self::Many(xs) => xs,
        }
    }
}

/// Everything a reviewer or the engine must see without running the flows.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub spec: String,
    pub version: u32,
    /// The dated `ctx` API the flows are written against.
    pub sdk: String,
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub site: IndexMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub urls: IndexMap<String, String>,
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub auth: IndexMap<String, Auth>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<Network>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tenants: Option<Tenants>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<Limits>,
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub flows: IndexMap<String, FlowDecl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests: Option<Tests>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<Health>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub legal: String,
    #[serde(default)]
    pub interval_minutes: Option<u32>,
    /// Share of open records a run may lose before the source is quarantined instead of closing them.
    #[serde(default)]
    pub max_drop: Option<f32>,
    #[serde(default)]
    pub mode: Mode,
    /// Delta mode only: days after its last sighting a record counts as closed.
    #[serde(default)]
    pub expire_days: Option<u32>,
}

/// How a run's records relate to what the source has open.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Every run lists everything open, so a record missing from a run is closed.
    #[default]
    Snapshot,
    /// Runs list only what is new or changed since `input.since`, records close by `expire_days`.
    Delta,
}

/// Run a flow once per company, read from a list file.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Tenants {
    pub file: String,
    #[serde(default)]
    pub filter: IndexMap<String, String>,
}

/// Enforced by the engine per identity and host.
/// How the site's requests leave the machine.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Network {
    /// A named exit for sites that answer only from some countries: every request goes through the proxy in
    /// `SITEDRIVER_EXIT_<NAME>` (`uk` reads `SITEDRIVER_EXIT_UK`, for example an HTTP proxy of a VPN container).
    #[serde(default)]
    pub exit: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    #[serde(default)]
    pub requests_per_minute: Option<u32>,
    #[serde(default)]
    pub concurrency: Option<u32>,
    /// Wall clock budget for one run of a flow, 120 seconds when missing.
    #[serde(default)]
    pub run_seconds: Option<u32>,
    /// Sandbox memory for one run, 512 MB when missing. Large JSON answers need room for the text and the tree.
    #[serde(default)]
    pub memory_mb: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Auth {
    Basic { username: String, password: String },
    Bearer { token: String },
    ApiKey {
        #[serde(default)]
        header: Option<String>,
        #[serde(default)]
        query: Option<String>,
        value: String,
    },
    Oauth2ClientCredentials {
        token_url: String,
        client_id: String,
        client_secret: String,
        #[serde(default)]
        scope: Option<String>,
    },
    /// Signs in by running a flow, `test` proves the session is live.
    LoginFlow { flow: String, test: SessionTest },
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionTest {
    pub url: String,
    #[serde(default)]
    pub css: Option<OneOrMany<String>>,
    #[serde(default)]
    pub jq: Option<String>,
}

/// A flow the manifest promises: an exported async function in `file`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FlowDecl {
    pub file: String,
    #[serde(default)]
    pub needs: Needs,
    /// Record type the flow emits, the embedding app's `Records` rules shape it.
    #[serde(default)]
    pub emits: Option<String>,
    #[serde(default)]
    pub inputs: IndexMap<String, InputDecl>,
    /// Input names shown to the user before the final step.
    #[serde(default)]
    pub approve: Vec<String>,
    /// The flow has one irreversible step behind `ctx.final`.
    #[serde(default, rename = "final")]
    pub is_final: bool,
    /// The flow reads the page main world. Reviewed by hand, refused during bot challenges.
    #[serde(default)]
    pub main_world: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Needs {
    #[serde(default)]
    pub identity: Identity,
    #[serde(default)]
    pub browser: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Identity {
    #[default]
    Anonymous,
    Credentials,
    BrowserProfile,
    UserSession,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InputDecl {
    #[serde(rename = "type")]
    pub kind: InputKind,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub optional: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InputKind {
    String,
    Number,
    Boolean,
    File,
    Object,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Tests {
    #[serde(default)]
    pub replay: Vec<Replay>,
    /// Flows run live up to their final step.
    #[serde(default)]
    pub dry_run: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Replay {
    pub flow: String,
    pub journal: String,
    #[serde(default)]
    pub expect: ExpectRecords,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExpectRecords {
    #[serde(default)]
    pub records_min: Option<u64>,
    /// Share of records that must have each field, 0.0 to 1.0.
    #[serde(default)]
    pub fields_filled: IndexMap<String, f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Health {
    pub schedule: String,
    /// Default inputs per flow for health runs.
    #[serde(default)]
    pub inputs: IndexMap<String, IndexMap<String, serde_json::Value>>,
}

// Argument types of the ctx host SDK. The TypeScript declarations follow these.

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Request {
    #[serde(default = "get")]
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub headers: IndexMap<String, String>,
    #[serde(default)]
    pub query: IndexMap<String, String>,
    #[serde(default)]
    pub json: Option<serde_json::Value>,
    #[serde(default)]
    pub form: Option<IndexMap<String, String>>,
    #[serde(default)]
    pub body: Option<String>,
    /// Name of a manifest auth block.
    #[serde(default)]
    pub auth: Option<String>,
    #[serde(default)]
    pub decode: Decode,
}

fn get() -> String {
    "GET".into()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Decode {
    #[default]
    Json,
    Xml,
    Rss,
    Html,
    Text,
}

/// Maps statuses to what the engine does with the response.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    #[serde(default)]
    pub gone: Vec<u16>,
    #[serde(default)]
    pub retry: Vec<u16>,
    #[serde(default)]
    pub rate_limited: Vec<u16>,
    #[serde(default)]
    pub refresh_auth_then_retry: Vec<u16>,
    #[serde(default)]
    pub ignore: Vec<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Assert {
    #[serde(default)]
    pub status: Option<OneOrMany<u16>>,
    #[serde(default)]
    pub css: Option<OneOrMany<String>>,
    #[serde(default)]
    pub text: Option<OneOrMany<String>>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub jq: Option<String>,
    #[serde(default)]
    pub severity: Severity,
    #[serde(default)]
    pub timeout: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    #[default]
    Fail,
    Warn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HandoffKind {
    SignIn,
    Password,
    Otp,
    Captcha,
    Consent,
}

/// `isolated` sees the DOM, storage and the page origin but not the site's JS variables. `main` sees the site's own
/// JS state; the engine refuses it while a bot challenge is on the page, reading there makes the challenge fail.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum World {
    #[default]
    Isolated,
    Main,
}
