//! The spec format (`sitedriver/v1`). These types are the format: the JSON Schema is generated from them.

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

/// A spec file: `site.yml`, `collect.yml` or `flows.yml`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SpecFile {
    pub spec: String,
    pub version: u32,
    /// Free form identity of the site, read by tools and people, never by the engine.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub site: IndexMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub urls: IndexMap<String, String>,
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub auth: IndexMap<String, Auth>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tenants: Option<Tenants>,
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub flows: IndexMap<String, Flow>,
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
}

/// Run a flow once per company, read from a list file.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Tenants {
    pub file: String,
    #[serde(default)]
    pub filter: IndexMap<String, String>,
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

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Flow {
    #[serde(default)]
    pub needs: Needs,
    pub steps: Vec<Step>,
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

/// At most one action key plus modifiers. A step without an action captures or asserts on the last response or page.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Step {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http: Option<Request>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_fetch: Option<Request>,
    #[serde(default, rename = "browser.goto", skip_serializing_if = "Option::is_none")]
    pub goto: Option<String>,
    #[serde(default, rename = "browser.click", skip_serializing_if = "Option::is_none")]
    pub click: Option<Target>,
    #[serde(default, rename = "browser.fill", skip_serializing_if = "Option::is_none")]
    pub fill: Option<Fill>,
    #[serde(default, rename = "browser.select", skip_serializing_if = "Option::is_none")]
    pub select: Option<Fill>,
    #[serde(default, rename = "browser.upload", skip_serializing_if = "Option::is_none")]
    pub upload: Option<Upload>,
    #[serde(default, rename = "browser.scroll", skip_serializing_if = "Option::is_none")]
    pub scroll: Option<Target>,
    #[serde(default, rename = "browser.wait", skip_serializing_if = "Option::is_none")]
    pub wait: Option<Condition>,
    #[serde(default, rename = "browser.eval", skip_serializing_if = "Option::is_none")]
    pub eval: Option<Eval>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emit: Option<Emit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<Handoff>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approve: Option<Approve>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<Run>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<Script>,

    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub capture: IndexMap<String, Extract>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assert: Option<OneOrMany<Assert>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<Condition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<Retry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on: Vec<Rule>,
    /// The irreversible step a dry run stops before.
    #[serde(default, rename = "final", skip_serializing_if = "std::ops::Not::not")]
    pub is_final: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paginate: Option<Paginate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub for_each: Option<ForEach>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Step>,
}

impl Step {
    /// Names of the action keys set on this step, more than one is a spec error.
    pub fn actions(&self) -> Vec<&'static str> {
        let set = [
            ("http", self.http.is_some()),
            ("page_fetch", self.page_fetch.is_some()),
            ("browser.goto", self.goto.is_some()),
            ("browser.click", self.click.is_some()),
            ("browser.fill", self.fill.is_some()),
            ("browser.select", self.select.is_some()),
            ("browser.upload", self.upload.is_some()),
            ("browser.scroll", self.scroll.is_some()),
            ("browser.wait", self.wait.is_some()),
            ("browser.eval", self.eval.is_some()),
            ("emit", self.emit.is_some()),
            ("handoff", self.handoff.is_some()),
            ("approve", self.approve.is_some()),
            ("run", self.run.is_some()),
            ("script", self.script.is_some()),
        ];
        set.into_iter().filter(|(_, on)| *on).map(|(name, _)| name).collect()
    }

    pub fn uses_browser(&self) -> bool {
        self.page_fetch.is_some()
            || self.goto.is_some()
            || self.click.is_some()
            || self.fill.is_some()
            || self.select.is_some()
            || self.upload.is_some()
            || self.scroll.is_some()
            || self.wait.is_some()
            || self.eval.is_some()
    }
}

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
    /// Name of an auth block.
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

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Target {
    /// One selector or a ranked list, the first one present wins.
    pub target: OneOrMany<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Fill {
    pub target: OneOrMany<String>,
    pub value: String,
    /// Keep the value out of logs, reports and fixtures.
    #[serde(default)]
    pub secret: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Upload {
    pub target: OneOrMany<String>,
    pub file: String,
}

/// Where a value comes from. Used for captures, emit fields, loop items and paging.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Extract {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jq: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub css: Option<OneOrMany<String>>,
    /// With `css`: read this attribute instead of the text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xpath: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<usize>,
    /// What `regex` runs on: `body` (default), `url` or a var name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cookie: Option<String>,
    /// `localStorage` or `sessionStorage`, with `key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// A template instead of a lookup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub redact: bool,
}

impl Extract {
    pub fn sources(&self) -> usize {
        [self.jq.is_some(), self.css.is_some(), self.xpath.is_some(), self.regex.is_some(), self.header.is_some(), self.cookie.is_some(), self.storage.is_some(), self.value.is_some()]
            .into_iter()
            .filter(|x| *x)
            .count()
    }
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
    pub jq: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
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

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Condition {
    /// An element is present and visible. `css` reads better in `browser.wait`, both mean the same.
    #[serde(default, alias = "css")]
    pub visible: Option<OneOrMany<String>>,
    #[serde(default)]
    pub not_visible: Option<OneOrMany<String>>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub text: Option<OneOrMany<String>>,
    /// A var that must be set.
    #[serde(default)]
    pub set: Option<String>,
    #[serde(default)]
    pub jq: Option<String>,
    #[serde(default)]
    pub ms: Option<u64>,
    #[serde(default)]
    pub timeout: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Retry {
    pub max: u32,
    #[serde(default)]
    pub backoff: Backoff,
    #[serde(default)]
    pub base: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Backoff {
    Fixed,
    #[default]
    Exponential,
}

/// Matched against a response or page, the first matching rule wins.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    #[serde(default)]
    pub status: Vec<u16>,
    #[serde(default)]
    pub css: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub jq: Option<String>,
    pub action: Action,
    /// For `handoff`.
    #[serde(default)]
    pub kind: Option<HandoffKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Retry,
    RateLimited,
    RefreshAuthThenRetry,
    Ignore,
    Fail,
    Gone,
    Handoff,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Paginate {
    pub strategy: Strategy,
    #[serde(default)]
    pub start: Option<u64>,
    #[serde(default)]
    pub step: Option<u64>,
    #[serde(default)]
    pub next: Option<Extract>,
    #[serde(default)]
    pub stop: Option<Condition>,
    #[serde(default)]
    pub max_pages: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Strategy {
    Page,
    Offset,
    Cursor,
    NextUrl,
    LinkHeader,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForEach {
    pub items: Extract,
    #[serde(rename = "as", default = "item")]
    pub name: String,
}

fn item() -> String {
    "item".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Emit {
    /// `job` is validated against werkright-core `RawJob`, other types are free form.
    #[serde(rename = "type")]
    pub kind: String,
    pub map: IndexMap<String, Extract>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Handoff {
    pub kind: HandoffKind,
    /// Var the human's answer goes into, for example an OTP.
    #[serde(default)]
    pub into: Option<String>,
    #[serde(default)]
    pub timeout: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HandoffKind {
    Password,
    Otp,
    Captcha,
    Consent,
    SignIn,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Approve {
    /// Inputs or vars shown to the user exactly as they will be sent.
    pub fields: Vec<String>,
    #[serde(default)]
    pub screenshot: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Run {
    Flow(String),
    With {
        flow: String,
        #[serde(default)]
        with: IndexMap<String, String>,
    },
}

impl Run {
    pub fn flow(&self) -> &str {
        match self {
            Self::Flow(f) | Self::With { flow: f, .. } => f,
        }
    }
}

/// JS evaluated inside the page. The result is the step's response for captures, asserts and loops.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Eval {
    /// Inline JS, or `file` for a script next to the spec. Exactly one of the two.
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub world: World,
    /// Wait for a returned promise.
    #[serde(default, rename = "await")]
    pub awaits: bool,
}

/// `isolated` sees the DOM, storage and the page's origin but not its JS variables. `main` sees the site's own
/// JS state; the engine refuses it while a bot challenge is on the page, reading there makes the challenge fail.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum World {
    #[default]
    Isolated,
    Main,
}

/// Escape hatch, a small JS function run in a sandbox. Specs using it are flagged in review.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Script {
    pub code: String,
    #[serde(default)]
    pub into: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Tests {
    #[serde(default)]
    pub replay: Vec<Replay>,
    #[serde(default)]
    pub dry_run: Option<Expect>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Replay {
    pub fixture: String,
    #[serde(default)]
    pub flow: Option<String>,
    pub expect: ExpectRecords,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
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
pub struct Expect {
    pub expect: ExpectAsserts,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExpectAsserts {
    pub asserts: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Health {
    pub schedule: String,
    /// A check that only passes on real data, never on an empty or signed out page.
    pub control: Condition,
}
