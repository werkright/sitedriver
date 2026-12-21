//! Runs one flow in QuickJS. SES lockdown freezes the intrinsics, the flow is evaluated in a Compartment with no
//! globals, and the only object it receives is a hardened `ctx` whose functions are the host calls below. Every
//! effect is journaled; in replay the journal answers instead of the network and the clock.

use crate::helpers;
use crate::journal::{Entry, Journal, Journaling};
use crate::spec::{Decode, Request, Rules};
use rquickjs::prelude::Async;
use rquickjs::{AsyncContext, AsyncRuntime, CatchResultExt, Function, Object, Promise};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SES: &str = include_str!("../vendor/ses-2.4.1.umd.min.js");

/// Runs inside the start compartment after lockdown. Builds `ctx` from the raw host functions, then removes them
/// from the global object so flow code can only reach the host through `ctx`.
const PRELUDE: &str = r#"
lockdown({ errorTaming: 'unsafe', consoleTaming: 'unsafe', overrideTaming: 'severe', stackFiltering: 'verbose' });
const host = globalThis.__host;
delete globalThis.__host;
const unwrap = (raw) => {
  const r = JSON.parse(raw);
  if (r.error !== undefined) { const e = new Error(r.error); e.name = r.kind || 'HostError'; throw e; }
  return r.ok;
};
const call = async (name, args) => unwrap(await host[name](JSON.stringify(args === undefined ? null : args)));
const callSync = (name, args) => unwrap(host[name](JSON.stringify(args === undefined ? null : args)));
// Ids this run already emitted, kept or skipped, so a listing that shows a job twice yields it once.
const seen = new Set();
const ctx = harden({
  http: (req, rules) => call('http', { req: typeof req === 'string' ? { url: req } : req, rules: rules || {} }),
  goto: (url, opts) => call('goto', { url, timeout: opts && opts.timeout }),
  page_fetch: (req, rules) => call('page_fetch', { req: typeof req === 'string' ? { url: req } : req, rules: rules || {} }),
  emit: (type, record) => { callSync('emit', { type, record }); },
  log: (...parts) => { callSync('log', parts.map(String).join(' ')); },
  now: () => call('now'),
  random: () => call('random'),
  sleep: (ms) => call('sleep', ms),
  html: (s) => callSync('html', s == null ? '' : String(s)),
  markdown: (s) => callSync('markdown', s == null ? '' : String(s)),
  iso: (s) => callSync('iso', s == null ? '' : String(s)),
  date: (v) => callSync('date', v === undefined ? null : v),
  pay: (min, max, currency, period) => callSync('pay', { min, max, currency, period }),
  pay_text: (text, period) => callSync('pay_text', { text: text == null ? '' : String(text), period }),
  workplace: (remote, hybrid, onsite) => (typeof remote === 'string' ? callSync('workplace_text', remote) : callSync('workplace', { remote, hybrid, onsite })),
  month: (v) => callSync('month', v === undefined ? null : v),
  known: (id) => callSync('known', String(id)),
  fresh: (id) => {
    id = String(id);
    if (seen.has(id)) return false;
    seen.add(id);
    if (callSync('known', id)) { callSync('emit', { type: 'keep', record: { external_id: id } }); return false; }
    return true;
  },
  jsonld: (html, type) => {
    const want = type || 'JobPosting';
    const found = [];
    const walk = (v) => { if (Array.isArray(v)) v.forEach(walk); else if (v && typeof v === 'object') { const t = v['@type']; if (t === want || (Array.isArray(t) && t.includes(want))) found.push(v); if (v['@graph']) walk(v['@graph']); } };
    for (const s of callSync('select', { html: html == null ? '' : String(html), css: 'script[type="application/ld+json"]' })) {
      // Hand written JSON-LD often has raw line breaks inside strings, as whitespace they are harmless.
      for (const text of [s.raw, s.raw.replace(/[\n\r\t]+/g, ' ')]) { try { walk(JSON.parse(text)); break; } catch (e) {} }
    }
    return found[0];
  },
  script_json: (html, marker) => callSync('script_json', { html: html == null ? '' : String(html), marker }) ?? undefined,
  keep: (id) => { callSync('emit', { type: 'keep', record: { external_id: String(id) } }); },
  select: (html, css) => { const r = callSync('select', { html: html == null ? '' : String(html), css }); if (!Array.isArray(r)) throw new TypeError(r.error); return r; },
  list: (x) => (x == null ? [] : Array.isArray(x) ? x : [x]),
  gone: (message) => { const e = new Error(message || 'gone'); e.name = 'Gone'; throw e; },
  click: (target) => call('act', { do: 'click', target }),
  fill: (target, value) => call('act', { do: 'fill', target, value: String(value) }),
  choose: (target, value) => call('act', { do: 'choose', target, value: String(value) }),
  upload: (target, files) => call('act', { do: 'upload', target, files: [].concat(files) }),
  wait: (until) => call('act', Object.assign({}, until, { do: 'wait' })),
  visible: (target) => call('act', { do: 'visible', target }),
  page: () => call('act', { do: 'read' }),
  eval: (code, opts) => call('act', { do: 'eval', code: String(code), world: (opts && opts.world) || 'isolated' }),
  screenshot: () => call('act', { do: 'screenshot' }),
  assert: async (cond) => {
    const t = cond && cond.timeout;
    const secs = typeof t === 'string' ? parseInt(t, 10) * (t.endsWith('m') ? 60 : 1) : t;
    try { await call('act', Object.assign({}, cond, { do: 'wait', timeout: secs || 10 })); }
    catch (e) { const err = new Error('assertion failed: ' + JSON.stringify(cond)); err.name = 'AssertFailed'; throw err; }
  },
  handoff: (opts) => call('handoff', opts || {}),
  approve: (fields, opts) => call('approve', { fields, screenshot: opts && opts.screenshot }),
  final: async (token, action) => { await call('final', { token }); return action(); },
});
globalThis.__run = async (code, flow, arg) => {
  try {
    const compartment = new Compartment({ __options__: true, globals: {} });
    const factory = compartment.evaluate('(function (module, exports) {\n' + code + '\n})');
    const module = { exports: {} };
    factory(module, module.exports);
    const fn = module.exports[flow];
    if (typeof fn !== 'function') throw new Error('the flow file exports no function named ' + flow);
    const out = await fn(ctx, JSON.parse(arg));
    return JSON.stringify({ ok: out === undefined ? null : out });
  } catch (e) {
    return JSON.stringify({ error: String((e && e.message) || e), kind: (e && e.name) || 'Error', stack: (e && e.stack) || '' });
  }
};
"#;

pub struct Limits {
    pub time: Duration,
    pub memory_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { time: Duration::from_secs(120), memory_bytes: 256 << 20 }
    }
}

/// What one flow run produced.
pub struct Outcome {
    pub records: Vec<(String, Value)>,
    pub journal: Vec<Entry>,
    /// The flow's return value, or how it failed. A `Gone` failure means the board or page no longer exists.
    pub result: Result<Value, Failure>,
    /// Replay only: journal entries the flow never reached.
    pub unused: usize,
}

#[derive(Debug, Clone)]
pub struct Failure {
    pub kind: String,
    pub message: String,
}

impl Failure {
    pub fn is_gone(&self) -> bool {
        self.kind == "Gone"
    }
}

/// The host side of one run: the HTTP client, the journal and what the flow emitted.
/// Spaces live requests of every run that shares it to the manifest's `requests_per_minute`.
pub struct Pacer {
    gap: Duration,
    next: Cell<Instant>,
}

impl Pacer {
    pub fn new(requests_per_minute: Option<u32>) -> Rc<Self> {
        let gap = requests_per_minute.filter(|r| *r > 0).map_or(Duration::ZERO, |r| Duration::from_secs(60) / r);
        Rc::new(Self { gap, next: Cell::new(Instant::now()) })
    }

    async fn turn(&self) {
        let now = Instant::now();
        let at = self.next.get().max(now);
        self.next.set(at + self.gap);
        if at > now {
            tokio::time::sleep(at - now).await;
        }
    }
}

pub type LocalFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + 'a>>;

/// Shapes the records a flow emits. The app embedding sitedriver owns its record types, so it decides what a
/// record of each kind must look like. `Err` drops the record with that reason.
pub trait Records {
    fn normalize(&self, kind: &str, record: Value) -> Result<Value, String>;
}

/// Strings trimmed, empty strings and nulls dropped, for every kind. The default when an app brings nothing.
pub struct Tidy;

impl Records for Tidy {
    fn normalize(&self, _kind: &str, record: Value) -> Result<Value, String> {
        Ok(tidy(record))
    }
}

/// A real browser behind `ctx.goto` and `ctx.page_fetch`. The server launches its own Chrome (feature `chrome`),
/// an agent can drive the user's browser through an extension instead.
pub trait Browser {
    /// Opens `url`, gets past interstitials, returns `{ url, title, html, gate: { kind, ... } }`.
    fn goto<'a>(&'a self, url: &'a str, timeout: Duration) -> LocalFuture<'a, Result<Value, String>>;
    /// `fetch` inside the current page's origin with its cookies, returns `{ status, headers, text }`.
    fn fetch<'a>(&'a self, method: &'a str, url: &'a str, headers: &'a Value, body: Option<&'a str>) -> LocalFuture<'a, Result<Value, String>>;
    /// One page action, `action.do` names it: click, fill, choose, upload, wait, visible, read, eval, screenshot.
    /// The server's Chrome and the agent's browser of the user implement the same actions.
    fn act<'a>(&'a self, action: &'a Value) -> LocalFuture<'a, Result<Value, String>> {
        let _ = action;
        Box::pin(async { Err("this browser takes no page input".to_string()) })
    }
    /// Releases what this handle opened (its tab). Runs that share a browser each take their own handle.
    fn close(&self) -> LocalFuture<'_, ()> {
        Box::pin(async {})
    }
}

/// The person a flow pauses for. The CLI asks on the terminal, an agent asks in its chat.
pub trait Human {
    /// Waits until the person did what `message` asks in the browser (sign in, a code, a captcha). `Err` when they
    /// gave up or the time ran out.
    fn handoff<'a>(&'a self, kind: &'a str, message: &'a str, timeout: Duration) -> LocalFuture<'a, Result<(), String>>;
    /// Shows the exact values (and a screenshot, base64 PNG) and returns whether the person approved them.
    fn approve<'a>(&'a self, fields: &'a Value, screenshot: Option<&'a str>) -> LocalFuture<'a, Result<bool, String>>;
}

/// What every run of one manifest shares: the http client, request pacing, the record rules and the browser.
pub struct Shared {
    pub client: reqwest::Client,
    pub pacer: Rc<Pacer>,
    pub base_url: Option<String>,
    pub records: Rc<dyn Records>,
    pub browser: Option<Rc<dyn Browser>>,
    /// The manifest's auth blocks, applied when a request names one.
    pub auth: indexmap::IndexMap<String, crate::spec::Auth>,
}

impl Shared {
    /// Adds a named auth block to a request. Secrets come from `SITEDRIVER_SECRET_<NAME>`, never from the spec.
    fn authorize(&self, name: &str, b: reqwest::RequestBuilder) -> Result<reqwest::RequestBuilder, String> {
        use crate::spec::Auth;
        let auth = self.auth.get(name).ok_or_else(|| format!("no auth block named {name} in the manifest"))?;
        Ok(match auth {
            Auth::Basic { username, password } => b.basic_auth(secret(username)?, Some(secret(password)?)),
            Auth::Bearer { token } => b.bearer_auth(secret(token)?),
            Auth::ApiKey { header: Some(h), value, .. } => b.header(h.as_str(), secret(value)?),
            Auth::ApiKey { query: Some(q), value, .. } => b.query(&[(q.as_str(), secret(value)?)]),
            Auth::ApiKey { .. } => return Err(format!("auth {name} needs a header or a query name")),
            Auth::Oauth2ClientCredentials { .. } | Auth::LoginFlow { .. } => return Err(format!("auth {name}: this auth type is not implemented yet")),
        })
    }

    fn browser(&self) -> Result<&Rc<dyn Browser>, String> {
        self.browser.as_ref().ok_or_else(|| "this host has no browser, ctx.goto and ctx.page_fetch are unavailable".to_string())
    }

    fn resolve(&self, url: &str) -> String {
        match (&self.base_url, url.starts_with('/')) {
            (Some(base), true) => format!("{}{}", base.trim_end_matches('/'), url),
            _ => url.to_string(),
        }
    }
}

pub struct Host {
    shared: Rc<Shared>,
    /// External ids the caller already stores for this scope, so flows skip their detail requests.
    known: HashSet<String>,
    journal: Journal,
    records: RefCell<Vec<(String, Value)>>,
    human: RefCell<Option<Rc<dyn Human>>>,
    /// Runs live up to `ctx.final` and stops there.
    dry_run: Cell<bool>,
    /// The flow may evaluate code in the page's own world (`main_world: true` in its declaration).
    main_world: Cell<bool>,
    /// Approval tokens and whether their final step ran.
    approvals: RefCell<std::collections::HashMap<String, bool>>,
}

impl Host {
    /// The records emitted since the last take. An app can take them while the flow still runs, to store a long
    /// run in batches; the outcome then holds only the rest.
    pub fn take_records(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut *self.records.borrow_mut())
    }

    pub fn new(shared: Rc<Shared>, known: HashSet<String>, journaling: Journaling) -> Rc<Self> {
        Rc::new(Self {
            shared,
            known,
            journal: Journal::new(journaling),
            records: RefCell::default(),
            human: RefCell::default(),
            dry_run: Cell::new(false),
            main_world: Cell::new(false),
            approvals: RefCell::default(),
        })
    }

    /// Who the flow pauses for. Without one, `handoff` and `approve` fail.
    pub fn set_human(&self, human: Rc<dyn Human>) {
        *self.human.borrow_mut() = Some(human);
    }

    pub fn set_dry_run(&self, on: bool) {
        self.dry_run.set(on);
    }

    pub fn set_main_world(&self, allowed: bool) {
        self.main_world.set(allowed);
    }

    fn human(&self) -> Result<Rc<dyn Human>, String> {
        self.human.borrow().clone().ok_or_else(|| "this host has no person to ask, ctx.handoff and ctx.approve are unavailable".to_string())
    }

    /// A page action. A `fill` value written as `{{ secrets.name }}` is filled in only here, the journal keeps the
    /// template, so a password never reaches it.
    async fn act(&self, args: String) -> String {
        let args: Value = serde_json::from_str(&args).unwrap_or(Value::Null);
        if args["do"] == "eval" && args["world"] == "main" && !self.main_world.get() {
            return envelope_err("TypeError", "ctx.eval in the main world needs main_world: true in the flow's declaration");
        }
        let mut live = args.clone();
        if let Some(v) = args["value"].as_str().filter(|v| SECRET.is_match(v)) {
            match secret(v) {
                Ok(filled) => live["value"] = json!(filled),
                Err(e) => return envelope_err("AuthError", &e),
            }
        }
        let raw = match self.recorded("act", &args, async {
            match self.shared.browser() {
                Ok(b) => match b.act(&live).await {
                    Ok(v) => json!({ "ok": v }),
                    Err(e) => json!({ "error": format!("{}: {e}", args["do"].as_str().unwrap_or("act")), "kind": "BrowserError" }),
                },
                Err(e) => json!({ "error": e, "kind": "BrowserError" }),
            }
        }).await {
            Ok(raw) => raw,
            Err(e) => return e,
        };
        raw.to_string()
    }

    async fn handoff(&self, args: String) -> String {
        let args: Value = serde_json::from_str(&args).unwrap_or(Value::Null);
        let kind = args["kind"].as_str().unwrap_or("sign_in").to_string();
        let message = args["message"].as_str().unwrap_or_default().to_string();
        let timeout = Duration::from_secs(args["timeout"].as_u64().unwrap_or(600));
        let raw = match self.recorded("handoff", &args, async {
            match self.human() {
                Ok(h) => match h.handoff(&kind, &message, timeout).await {
                    Ok(()) => json!({ "ok": null }),
                    Err(e) => json!({ "error": e, "kind": "HandoffFailed" }),
                },
                Err(e) => json!({ "error": e, "kind": "HandoffFailed" }),
            }
        }).await {
            Ok(raw) => raw,
            Err(e) => return e,
        };
        raw.to_string()
    }

    /// Shows the values, returns a token bound to them when the person approves.
    async fn approve(&self, args: String) -> String {
        let args: Value = serde_json::from_str(&args).unwrap_or(Value::Null);
        let fields = args["fields"].clone();
        let mut shot = args["screenshot"].as_str().map(str::to_string);
        if args["screenshot"] == Value::Bool(true) && !self.journal.is_replay()
            && let Ok(b) = self.shared.browser()
        {
            shot = b.act(&json!({ "do": "screenshot" })).await.ok().and_then(|v| v.as_str().map(str::to_string));
        }
        // The journal keeps the approved values, not the screenshot.
        let entry = json!({ "fields": fields });
        let raw = match self.recorded("approve", &entry, async {
            match self.human() {
                Ok(h) => match h.approve(&fields, shot.as_deref()).await {
                    Ok(true) => json!({ "ok": format!("approval-{:016x}-{:016x}", fastrand::u64(..), fastrand::u64(..)) }),
                    Ok(false) => json!({ "error": "the person did not approve", "kind": "NotApproved" }),
                    Err(e) => json!({ "error": e, "kind": "NotApproved" }),
                },
                Err(e) => json!({ "error": e, "kind": "NotApproved" }),
            }
        }).await {
            Ok(raw) => raw,
            Err(e) => return e,
        };
        if let Some(token) = raw["ok"].as_str() {
            self.approvals.borrow_mut().insert(token.to_string(), false);
        }
        raw.to_string()
    }

    /// The gate of the one irreversible step: a token from `approve`, used once. A dry run stops here.
    fn final_step(&self, args: String) -> String {
        let token = serde_json::from_str::<Value>(&args).ok().and_then(|v| v["token"].as_str().map(str::to_string)).unwrap_or_default();
        let mut approvals = self.approvals.borrow_mut();
        match approvals.get(&token) {
            None => return envelope_err("NotApproved", "ctx.final needs a token from ctx.approve"),
            Some(true) => return envelope_err("NotApproved", "this approval was already used"),
            Some(false) => {}
        }
        if self.dry_run.get() {
            return envelope_err("DryRun", "dry run stopped before the final step");
        }
        approvals.insert(token, true);
        envelope_ok(Value::Null)
    }

    /// Answers a host call from the journal in replay, else runs it live and records it.
    async fn recorded(&self, call: &str, args: &Value, live: impl Future<Output = Value>) -> Result<Value, String> {
        if self.journal.is_replay() {
            return self.journal.next(call, args).map_err(|e| envelope_err("ReplayMismatch", &e));
        }
        let started = Instant::now();
        let raw = live.await;
        self.journal.push(call, args.clone(), raw.clone(), started.elapsed().as_millis() as u64);
        Ok(raw)
    }

    /// Status rules and decoding shared by `http` and `page_fetch`.
    fn finish(raw: Value, req: &Request, rules: &Rules) -> String {
        if raw.get("error").is_some() {
            return raw.to_string();
        }
        let status = raw["ok"]["status"].as_u64().unwrap_or(0) as u16;
        if rules.gone.contains(&status) {
            return envelope_err("Gone", &format!("{} answered {status}", req.url));
        }
        if status >= 400 && !rules.ignore.contains(&status) {
            return envelope_err("HttpStatus", &format!("{} answered {status}", req.url));
        }
        decorate(raw["ok"].clone(), req.decode)
    }

    fn parse_request(args: &Value, call: &str) -> Result<(Request, Rules), String> {
        match (serde_json::from_value::<Request>(args["req"].clone()), serde_json::from_value::<Rules>(args["rules"].clone())) {
            (Ok(req), Ok(rules)) => Ok((req, rules)),
            (Err(e), _) | (_, Err(e)) => Err(envelope_err("TypeError", &format!("ctx.{call}: {e}"))),
        }
    }

    /// Opens a page in the real browser, passing interstitials, and returns its html.
    async fn goto(&self, args: String) -> String {
        let args: Value = serde_json::from_str(&args).unwrap_or(Value::Null);
        let url = self.shared.resolve(args["url"].as_str().unwrap_or_default());
        let secs = args["timeout"].as_u64().unwrap_or(60);
        let raw = match self.recorded("goto", &args, async {
            self.shared.pacer.turn().await;
            match self.shared.browser() {
                Ok(b) => match b.goto(&url, Duration::from_secs(secs)).await {
                    Ok(v) => json!({ "ok": v }),
                    Err(e) => json!({ "error": format!("{url}: {e}"), "kind": "BrowserError" }),
                },
                Err(e) => json!({ "error": e, "kind": "BrowserError" }),
            }
        }).await {
            Ok(raw) => raw,
            Err(e) => return e,
        };
        let (kind, detail) = match raw["ok"]["gate"]["kind"].as_str() {
            Some("failed") => ("Blocked", "the challenge was not passed".to_string()),
            Some("walled") => ("Blocked", format!("{} wall", raw["ok"]["gate"]["wall"].as_str().unwrap_or("unknown"))),
            Some("unreachable") => ("NetworkError", raw["ok"]["gate"]["code"].as_str().unwrap_or_default().to_string()),
            _ => return raw.to_string(),
        };
        envelope_err(kind, &format!("{url}: {detail}"))
    }

    /// `fetch` inside the browser tab's current origin, with its cookies. Needs a `goto` on that site first.
    async fn page_fetch(&self, args: String) -> String {
        let args: Value = serde_json::from_str(&args).unwrap_or(Value::Null);
        let (req, rules) = match Self::parse_request(&args, "page_fetch") {
            Ok(x) => x,
            Err(e) => return e,
        };
        let url = self.shared.resolve(&req.url);
        let body = req.json.as_ref().map(Value::to_string).or_else(|| req.body.clone());
        let mut headers = json!(req.headers);
        if req.json.is_some() {
            headers["content-type"] = json!("application/json");
        }
        let raw = match self.recorded("page_fetch", &args, async {
            self.shared.pacer.turn().await;
            match self.shared.browser() {
                Ok(b) => match b.fetch(&req.method.to_uppercase(), &url, &headers, body.as_deref()).await {
                    Ok(r) if r["status"].is_u64() => json!({ "ok": r }),
                    Ok(_) => json!({ "error": format!("{url}: fetch in page failed"), "kind": "NetworkError" }),
                    Err(e) => json!({ "error": format!("{url}: {e}"), "kind": "BrowserError" }),
                },
                Err(e) => json!({ "error": e, "kind": "BrowserError" }),
            }
        }).await {
            Ok(raw) => raw,
            Err(e) => return e,
        };
        Self::finish(raw, &req, &rules)
    }

    async fn http(&self, args: String) -> String {
        let args: Value = serde_json::from_str(&args).unwrap_or(Value::Null);
        let (req, rules) = match Self::parse_request(&args, "http") {
            Ok(x) => x,
            Err(e) => return e,
        };
        match self.recorded("http", &args, self.send(&req, &rules)).await {
            Ok(raw) => Self::finish(raw, &req, &rules),
            Err(e) => e,
        }
    }

    /// Sends a request, retrying network errors and the rule's retry and rate limit statuses with backoff.
    async fn send(&self, req: &Request, rules: &Rules) -> Value {
        let url = self.shared.resolve(&req.url);
        let mut last = Value::Null;
        let mut wait = Duration::ZERO;
        for attempt in 0..4u32 {
            if attempt > 0 {
                tokio::time::sleep(wait).await;
            }
            self.shared.pacer.turn().await;
            let method = reqwest::Method::from_bytes(req.method.to_uppercase().as_bytes()).unwrap_or(reqwest::Method::GET);
            let mut b = self.shared.client.request(method, &url).query(&req.query.iter().collect::<Vec<_>>());
            if let Some(name) = &req.auth {
                b = match self.shared.authorize(name, b) {
                    Ok(b) => b,
                    Err(e) => return json!({ "error": e, "kind": "AuthError" }),
                };
            }
            for (k, v) in &req.headers {
                b = b.header(k, v);
            }
            if let Some(j) = &req.json {
                b = b.json(j);
            } else if let Some(f) = &req.form {
                b = b.form(f);
            } else if let Some(body) = &req.body {
                b = b.body(body.clone());
            }
            match b.send().await {
                Ok(res) => {
                    let status = res.status().as_u16();
                    let headers: serde_json::Map<String, Value> =
                        res.headers().iter().filter_map(|(k, v)| Some((k.as_str().to_string(), Value::String(v.to_str().ok()?.to_string())))).collect();
                    let text = match read_capped(res).await {
                        Ok(text) => text,
                        Err(BodyError::TooLarge) => return json!({ "error": format!("{url}: answer larger than {} MB", MAX_RESPONSE >> 20), "kind": "TooLarge" }),
                        Err(BodyError::Broken(e)) => {
                            wait = Duration::from_secs(1 << attempt);
                            last = json!({ "error": format!("{url}: {e}"), "kind": "NetworkError" });
                            continue;
                        }
                    };
                    let limited = (status == 429 && !rules.ignore.contains(&status)) || rules.rate_limited.contains(&status);
                    let backoff = if limited { 15 * u64::from(attempt + 1) } else { 1 << attempt };
                    // Retry-After is seconds or an HTTP date. Some sites send 0 while they throttle, which says nothing.
                    let after = headers.get("retry-after").and_then(Value::as_str).and_then(|v| {
                        v.parse().ok().or_else(|| u64::try_from(chrono::DateTime::parse_from_rfc2822(v).ok()?.timestamp() - chrono::Utc::now().timestamp()).ok())
                    });
                    let after = after.filter(|s| *s > 0);
                    wait = Duration::from_secs(after.unwrap_or(backoff).min(120));
                    last = json!({ "ok": { "status": status, "headers": headers, "text": text } });
                    if !(limited || rules.retry.contains(&status)) {
                        return last;
                    }
                }
                Err(e) => {
                    wait = Duration::from_secs(1 << attempt);
                    last = json!({ "error": format!("{url}: {e}"), "kind": "NetworkError" });
                }
            }
        }
        last
    }

    fn emit(&self, args: String) -> String {
        let args: Value = serde_json::from_str(&args).unwrap_or(Value::Null);
        let kind = args["type"].as_str().unwrap_or_default().to_string();
        if kind.is_empty() || !args["record"].is_object() {
            return envelope_err("TypeError", "ctx.emit(type, record) needs a type name and an object");
        }
        let stored = match self.shared.records.normalize(&kind, args["record"].clone()) {
            Ok(record) => {
                self.records.borrow_mut().push((kind.clone(), record.clone()));
                record
            }
            Err(why) => {
                eprintln!("{kind} record dropped: {why}");
                Value::Null
            }
        };
        // The journal holds the record as stored, after the app's rules, so replay fails on a changed result but
        // not on a cleanup that only drops coercions the rules already do.
        let entry = json!({ "type": kind, "record": stored });
        if self.journal.is_replay() {
            return match self.journal.next("emit", &entry) {
                Ok(raw) => raw.to_string(),
                Err(e) => envelope_err("ReplayMismatch", &e),
            };
        }
        self.journal.push("emit", entry, json!({ "ok": null }), 0);
        envelope_ok(Value::Null)
    }

    /// The clock and randomness: recorded live, answered from the journal in replay.
    fn effect(&self, call: &str, args: Value, live: impl FnOnce() -> Value) -> String {
        if self.journal.is_replay() {
            return match self.journal.next(call, &args) {
                Ok(raw) => raw.to_string(),
                Err(e) => envelope_err("ReplayMismatch", &e),
            };
        }
        let raw = json!({ "ok": live() });
        self.journal.push(call, args, raw.clone(), 0);
        raw.to_string()
    }
}

/// Strings trimmed, empty strings and nulls dropped, recursively.
pub fn tidy(v: Value) -> Value {
    match v {
        Value::String(s) => Value::String(s.trim().to_string()),
        Value::Array(items) => Value::Array(items.into_iter().map(tidy).filter(|x| !matches!(x, Value::String(s) if s.is_empty()) && !x.is_null()).collect()),
        Value::Object(map) => Value::Object(map.into_iter().map(|(k, x)| (k, tidy(x))).filter(|(_, x)| !matches!(x, Value::String(s) if s.is_empty()) && !x.is_null()).collect()),
        other => other,
    }
}

/// The largest answer a flow may read. Each answer is held several times (text, decoded tree, the string the
/// sandbox receives), outside the sandbox memory limit, so one huge feed could take the whole process.
const MAX_RESPONSE: usize = 32 << 20;

enum BodyError {
    TooLarge,
    /// The connection broke or the compression was cut off while the body came in, worth another attempt.
    Broken(reqwest::Error),
}

/// Reads the body up to `MAX_RESPONSE` and decodes it by the charset of its Content-Type, UTF-8 when none is named.
async fn read_capped(mut res: reqwest::Response) -> Result<String, BodyError> {
    let charset = res
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').find_map(|p| p.trim().strip_prefix("charset=").map(|c| c.trim_matches('"').to_string())));
    let encoding = charset.and_then(|c| encoding_rs::Encoding::for_label(c.as_bytes())).unwrap_or(encoding_rs::UTF_8);
    if res.content_length().is_some_and(|n| n > MAX_RESPONSE as u64) {
        return Err(BodyError::TooLarge);
    }
    let mut body = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(BodyError::Broken)? {
        if body.len() + chunk.len() > MAX_RESPONSE {
            return Err(BodyError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(encoding.decode(&body).0.into_owned())
}

fn decorate(mut res: Value, decode: Decode) -> String {
    let text = res["text"].as_str().unwrap_or_default().to_string();
    match decode {
        Decode::Json => res["json"] = serde_json::from_str(&text).unwrap_or(Value::Null),
        Decode::Xml | Decode::Rss => res["xml"] = crate::xml::to_json(&text).unwrap_or(Value::Null),
        Decode::Html | Decode::Text => {}
    }
    envelope_ok(res)
}

fn envelope_ok(v: Value) -> String {
    json!({ "ok": v }).to_string()
}

fn envelope_err(kind: &str, message: &str) -> String {
    json!({ "error": message, "kind": kind }).to_string()
}

fn pure(f: impl Fn(Value) -> Value + 'static) -> impl Fn(String) -> String + 'static {
    move |args: String| envelope_ok(f(serde_json::from_str(&args).unwrap_or(Value::Null)))
}

/// Run `flow` from a CommonJS bundle `code` with `arg` (the tenant or the inputs).
pub async fn run(code: &str, flow: &str, arg: &Value, host: Rc<Host>, limits: &Limits) -> anyhow::Result<Outcome> {
    let rt = AsyncRuntime::new()?;
    rt.set_memory_limit(limits.memory_bytes).await;
    rt.set_max_stack_size(1 << 20).await;
    let deadline_ms = Arc::new(AtomicU64::new(now_ms() + limits.time.as_millis() as u64));
    let deadline = deadline_ms.clone();
    rt.set_interrupt_handler(Some(Box::new(move || now_ms() > deadline.load(Ordering::Relaxed)))).await;
    let context = AsyncContext::full(&rt).await?;

    let code = code.to_string();
    let flow = flow.to_string();
    let arg = arg.to_string();
    let h = host.clone();
    let run = context.async_with(async |ctx| {
        let setup = || -> rquickjs::Result<()> {
            ctx.eval::<(), _>("globalThis.console = { log() {}, info() {}, warn() {}, error() {}, debug() {} };")?;
            ctx.eval::<(), _>(SES)?;
            let raw = Object::new(ctx.clone())?;
            let hh = h.clone();
            raw.set("http", Function::new(ctx.clone(), Async(move |args: String| { let hh = hh.clone(); async move { hh.http(args).await } }))?)?;
            let hh = h.clone();
            raw.set("goto", Function::new(ctx.clone(), Async(move |args: String| { let hh = hh.clone(); async move { hh.goto(args).await } }))?)?;
            let hh = h.clone();
            raw.set("page_fetch", Function::new(ctx.clone(), Async(move |args: String| { let hh = hh.clone(); async move { hh.page_fetch(args).await } }))?)?;
            let hh = h.clone();
            raw.set("act", Function::new(ctx.clone(), Async(move |args: String| { let hh = hh.clone(); async move { hh.act(args).await } }))?)?;
            let hh = h.clone();
            raw.set("handoff", Function::new(ctx.clone(), Async(move |args: String| { let hh = hh.clone(); async move { hh.handoff(args).await } }))?)?;
            let hh = h.clone();
            raw.set("approve", Function::new(ctx.clone(), Async(move |args: String| { let hh = hh.clone(); async move { hh.approve(args).await } }))?)?;
            let hh = h.clone();
            raw.set("final", Function::new(ctx.clone(), Async(move |args: String| { let hh = hh.clone(); async move { hh.final_step(args) } }))?)?;
            let hh = h.clone();
            raw.set("emit", Function::new(ctx.clone(), move |args: String| hh.emit(args))?)?;
            raw.set("log", Function::new(ctx.clone(), |args: String| { eprintln!("flow: {}", serde_json::from_str::<String>(&args).unwrap_or(args)); envelope_ok(Value::Null) })?)?;
            let hh = h.clone();
            raw.set("now", Function::new(ctx.clone(), Async(move |_: String| { let hh = hh.clone(); async move { hh.effect("now", Value::Null, || json!(now_ms())) } }))?)?;
            let hh = h.clone();
            raw.set("random", Function::new(ctx.clone(), Async(move |_: String| { let hh = hh.clone(); async move { hh.effect("random", Value::Null, || json!(fastrand::f64())) } }))?)?;
            let hh = h.clone();
            raw.set("sleep", Function::new(ctx.clone(), Async(move |args: String| {
                let hh = hh.clone();
                async move {
                    let ms = serde_json::from_str::<u64>(&args).unwrap_or(0).min(60_000);
                    if !hh.journal.is_replay() {
                        tokio::time::sleep(Duration::from_millis(ms)).await;
                    }
                    hh.effect("sleep", json!(ms), || Value::Null)
                }
            }))?)?;
            let hh = h.clone();
            raw.set("known", Function::new(ctx.clone(), move |args: String| {
                let id: String = serde_json::from_str(&args).unwrap_or_default();
                let live = hh.known.contains(&id);
                hh.effect("known", json!(id), || json!(live))
            }))?;
            raw.set("html", Function::new(ctx.clone(), pure(|v| json!(helpers::html(v.as_str().unwrap_or_default())))))?;
            raw.set("markdown", Function::new(ctx.clone(), pure(|v| json!(helpers::markdown(v.as_str().unwrap_or_default())))))?;
            raw.set("script_json", Function::new(ctx.clone(), pure(|v| helpers::script_json(v["html"].as_str().unwrap_or_default(), v["marker"].as_str().unwrap_or_default()))))?;
            raw.set("select", Function::new(ctx.clone(), pure(|v| helpers::select(v["html"].as_str().unwrap_or_default(), v["css"].as_str().unwrap_or_default()))))?;
            raw.set("workplace_text", Function::new(ctx.clone(), pure(|v| json!(helpers::workplace_text(v.as_str().unwrap_or_default())))))?;
            raw.set("month", Function::new(ctx.clone(), pure(|v| json!(helpers::month(&v)))))?;
            raw.set("iso", Function::new(ctx.clone(), pure(|v| json!(helpers::iso(v.as_str().unwrap_or_default())))))?;
            raw.set("date", Function::new(ctx.clone(), pure(|v| json!(helpers::date(&v)))))?;
            raw.set("pay_text", Function::new(ctx.clone(), pure(|v| helpers::pay_text(v["text"].as_str().unwrap_or_default(), v["period"].as_str()))))?;
            raw.set("pay", Function::new(ctx.clone(), pure(|v| helpers::pay(&v["min"], &v["max"], &v["currency"], &v["period"]))))?;
            raw.set("workplace", Function::new(ctx.clone(), pure(|v| json!(helpers::workplace(v["remote"].as_bool(), v["hybrid"].as_bool(), v["onsite"].as_bool())))))?;
            ctx.globals().set("__host", raw)?;
            ctx.eval::<(), _>(PRELUDE)?;
            Ok(())
        };
        if let Err(e) = setup().catch(&ctx) {
            return Err(anyhow::anyhow!("engine setup failed: {e}"));
        }
        let runner: Function = ctx.globals().get("__run").map_err(|e| anyhow::anyhow!("{e}"))?;
        let promise: Promise = runner.call((code, flow, arg)).catch(&ctx).map_err(|e| anyhow::anyhow!("{e}"))?;
        let out: String = promise.into_future::<String>().await.catch(&ctx).map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok::<String, anyhow::Error>(out)
    });
    let out: String = match tokio::time::timeout(limits.time, run).await {
        Ok(Ok(Ok(out))) => out,
        // QuickJS reports an exhausted heap only as a failed job.
        Ok(Ok(Err(e))) if e.to_string().contains("queued job") => json!({ "error": format!("{e}, most likely the sandbox memory limit (limits.memory_mb)"), "kind": "EngineError" }).to_string(),
        Ok(Ok(Err(e))) => json!({ "error": e.to_string(), "kind": "EngineError" }).to_string(),
        Ok(Err(e)) => json!({ "error": e.to_string(), "kind": "EngineError" }).to_string(),
        Err(_) => json!({ "error": format!("flow exceeded {:?}", limits.time), "kind": "Timeout" }).to_string(),
    };
    let _ = rt.idle().await;
    let parsed: Value = serde_json::from_str(&out).unwrap_or(Value::Null);
    let result = match parsed.get("error") {
        Some(err) => Err(Failure { kind: parsed["kind"].as_str().unwrap_or("Error").into(), message: err.as_str().unwrap_or_default().into() }),
        None => Ok(parsed["ok"].clone()),
    };
    Ok(Outcome { records: host.take_records(), journal: host.journal.take(), result, unused: host.journal.leftover() })
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

static SECRET: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"\{\{\s*secrets\.([A-Za-z0-9_]+)\s*\}\}").unwrap());

/// Fills `{{ secrets.name }}` from the environment variable `SITEDRIVER_SECRET_NAME`.
fn secret(template: &str) -> Result<String, String> {
    let mut missing = None;
    let out = SECRET.replace_all(template, |c: &regex::Captures| {
        let var = format!("SITEDRIVER_SECRET_{}", c[1].to_uppercase());
        std::env::var(&var).unwrap_or_else(|_| {
            missing = Some(var);
            String::new()
        })
    });
    match missing {
        Some(var) => Err(format!("{var} is not set")),
        None => Ok(out.into_owned()),
    }
}
