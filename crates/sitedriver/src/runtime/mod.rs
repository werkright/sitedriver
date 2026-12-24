//! Runs one flow in QuickJS. SES lockdown freezes the intrinsics, the flow is evaluated in a Compartment with no
//! globals, and the only object it receives is a hardened `ctx` whose functions are the host calls below. Every
//! effect is journaled; in replay the journal answers instead of the network and the clock.

use crate::helpers::{dates, pay, place, text};

mod body;
use body::{MAX_RESPONSE, read_capped};
use crate::journal::{Entry, Journal, Journaling};
use crate::spec::{Decode, Request, Rules};
use rquickjs::prelude::Async;
use rquickjs::{AsyncContext, AsyncRuntime, CatchResultExt, Function, Object, Promise};
use serde::Deserialize;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SES: &str = include_str!("../../vendor/ses-2.4.1.umd.min.js");

/// Runs inside the start compartment after lockdown. Builds `ctx` from the raw host functions, then removes them
/// from the global object so flow code can only reach the host through `ctx`.
const PRELUDE: &str = include_str!("prelude.js");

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
    pub fn new(kind: &str, message: impl std::fmt::Display) -> Self {
        Self { kind: kind.into(), message: message.to_string() }
    }

    pub fn is_gone(&self) -> bool {
        self.kind == "Gone"
    }
}

/// What a host call gives the flow, a value or the error it throws. The journal and the sandbox hold it as
/// `{ "ok": value }` or `{ "error": message, "kind": name }`.
type Answer = Result<Value, Failure>;

fn envelope(answer: &Answer) -> Value {
    match answer {
        Ok(v) => json!({ "ok": v }),
        Err(f) => json!({ "error": f.message, "kind": f.kind }),
    }
}

fn opened(envelope: &Value) -> Answer {
    match envelope["error"].as_str() {
        Some(message) => Err(Failure::new(envelope["kind"].as_str().unwrap_or("Error"), message)),
        None => Ok(envelope["ok"].clone()),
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
    fn authorize(&self, name: &str, b: reqwest::RequestBuilder) -> Result<reqwest::RequestBuilder, Failure> {
        use crate::spec::Auth;
        let wrong = |why: &str| Failure::new("AuthError", format!("auth {name} {why}"));
        Ok(match self.auth.get(name).ok_or_else(|| wrong("is no auth block of the manifest"))? {
            Auth::Basic { username, password } => b.basic_auth(secret(username)?, Some(secret(password)?)),
            Auth::Bearer { token } => b.bearer_auth(secret(token)?),
            Auth::ApiKey { header: Some(h), value, .. } => b.header(h.as_str(), secret(value)?),
            Auth::ApiKey { query: Some(q), value, .. } => b.query(&[(q.as_str(), secret(value)?)]),
            Auth::ApiKey { .. } => return Err(wrong("needs a header or a query name")),
            Auth::Oauth2ClientCredentials { .. } | Auth::LoginFlow { .. } => return Err(wrong("has a type that is not implemented yet")),
        })
    }

    fn browser(&self) -> Result<&Rc<dyn Browser>, Failure> {
        self.browser.as_ref().ok_or_else(|| Failure::new("BrowserError", "this host has no browser, ctx.goto and ctx.page_fetch are unavailable"))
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
    /// The files a person handed over, the input's `files`, one path per line.
    files: RefCell<Vec<(String, String)>>,
    /// Approval tokens and whether their final step ran.
    approvals: RefCell<std::collections::HashMap<String, bool>>,
    /// When the run is out of time, in milliseconds since the epoch, `STOPPED` while a person is asked.
    deadline_ms: Arc<AtomicU64>,
}

const STOPPED: u64 = u64::MAX;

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
            files: RefCell::default(),
            approvals: RefCell::default(),
            deadline_ms: Arc::new(AtomicU64::new(STOPPED)),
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

    fn human(&self, kind: &str) -> Result<Rc<dyn Human>, Failure> {
        self.human.borrow().clone().ok_or_else(|| Failure::new(kind, "this host has no person to ask, ctx.handoff and ctx.approve are unavailable"))
    }

    /// Waits for a person with the run's clock stopped, reading an approval takes as long as it takes.
    async fn off_the_clock<T>(&self, asked: impl Future<Output = T>) -> T {
        let deadline = self.deadline_ms.swap(STOPPED, Ordering::Relaxed);
        let left = deadline.saturating_sub(now_ms());
        let answer = asked.await;
        if deadline != STOPPED {
            self.deadline_ms.store(now_ms() + left, Ordering::Relaxed);
        }
        answer
    }

    /// The host calls a flow awaits.
    async fn call(&self, name: &str, args: Value) -> Answer {
        match name {
            "http" => self.http(args).await,
            "goto" => self.goto(args).await,
            "page_fetch" => self.page_fetch(args).await,
            "act" => self.act(args).await,
            "handoff" => self.handoff(args).await,
            "approve" => self.approve(args).await,
            "final" => self.final_step(&args),
            "now" => self.recorded(name, Value::Null, async { Ok(json!(now_ms())) }).await,
            "random" => self.recorded(name, Value::Null, async { Ok(json!(fastrand::f64())) }).await,
            "sleep" => {
                let ms = args.as_u64().unwrap_or(0).min(60_000);
                let nap = async {
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                    Ok(Value::Null)
                };
                self.recorded(name, json!(ms), nap).await
            }
            _ => Err(Failure::new("TypeError", format!("no host call {name}"))),
        }
    }

    /// The host calls that answer at once, the last ones pure.
    fn call_sync(&self, name: &str, args: Value) -> Answer {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        Ok(match name {
            "emit" => return self.emit(args),
            "known" => return self.effect(name, args.clone(), || json!(self.known.contains(&text(&args)))),
            "log" => {
                eprintln!("flow: {}", text(&args));
                Value::Null
            }
            "html" => json!(text::html(&text(&args))),
            "markdown" => json!(text::markdown(&text(&args))),
            "script_json" => text::script_json(&text(&args["html"]), &text(&args["marker"])),
            "select" => json!(text::select(&text(&args["html"]), &text(&args["css"])).map_err(|e| Failure::new("TypeError", e))?),
            "iso" => json!(place::iso(&text(&args))),
            "workplace" => json!(place::workplace(args["remote"].as_bool(), args["hybrid"].as_bool(), args["onsite"].as_bool())),
            "workplace_text" => json!(place::workplace_text(&text(&args))),
            "date" => json!(dates::date(&args)),
            "month" => json!(dates::month(&args)),
            "btoa" => json!(text::btoa(&text(&args)).map_err(|e| Failure::new("TypeError", e))?),
            "atob" => json!(text::atob(&text(&args)).map_err(|e| Failure::new("TypeError", e))?),
            "pay" => pay::pay(&args["min"], &args["max"], &args["currency"], &args["period"]),
            "pay_text" => pay::pay_text(&text(&args["text"]), args["period"].as_str()),
            _ => return Err(Failure::new("TypeError", format!("no host call {name}"))),
        })
    }

    /// Answers a host call from the journal in replay, else runs it live and records it.
    async fn recorded(&self, call: &str, args: Value, live: impl Future<Output = Answer>) -> Answer {
        if self.journal.is_replay() {
            return self.replayed(call, &args);
        }
        let started = Instant::now();
        let answer = live.await;
        self.journal.push(call, args, envelope(&answer), started.elapsed().as_millis() as u64);
        answer
    }

    /// `recorded` for a call that does not wait.
    fn effect(&self, call: &str, args: Value, live: impl FnOnce() -> Value) -> Answer {
        if self.journal.is_replay() {
            return self.replayed(call, &args);
        }
        let answer = Ok(live());
        self.journal.push(call, args, envelope(&answer), 0);
        answer
    }

    fn replayed(&self, call: &str, args: &Value) -> Answer {
        opened(&self.journal.next(call, args).map_err(|e| Failure::new("ReplayMismatch", e))?)
    }

    /// A page action. A `fill` value written as `{{ secrets.name }}` is filled in only here, the journal keeps the
    /// template, so a password never reaches it.
    async fn act(&self, args: Value) -> Answer {
        if args["do"] == "eval" && args["world"] == "main" && !self.main_world.get() {
            return Err(Failure::new("TypeError", "ctx.eval in the main world needs main_world: true in the flow's declaration"));
        }
        let mut action = args.clone();
        if let Some(v) = args["value"].as_str().filter(|v| SECRET.is_match(v)) {
            action["value"] = json!(secret(v)?);
        }
        let live = async { self.shared.browser()?.act(&action).await.map_err(|e| Failure::new("BrowserError", format!("{}: {e}", action["do"].as_str().unwrap_or("act")))) };
        self.recorded("act", args, live).await
    }

    async fn handoff(&self, args: Value) -> Answer {
        let kind = args["kind"].as_str().unwrap_or("sign_in").to_string();
        let message = args["message"].as_str().unwrap_or_default().to_string();
        let timeout = Duration::from_secs(args["timeout"].as_u64().unwrap_or(600));
        let live = async {
            self.off_the_clock(self.human("HandoffFailed")?.handoff(&kind, &message, timeout)).await.map_err(|e| Failure::new("HandoffFailed", e))?;
            Ok(Value::Null)
        };
        self.recorded("handoff", args, live).await
    }

    /// The first file that is missing, empty or not to be read. Asked before the approval, a page notices it only after.
    fn unreadable(&self) -> Option<Failure> {
        let fits = |path: &str| std::fs::File::open(path).and_then(|f| f.metadata()).is_ok_and(|m| m.is_file() && m.len() > 0);
        let files = self.files.borrow();
        let (id, _) = files.iter().find(|(_, path)| !fits(path))?;
        Some(Failure::new("Error", format!("the file for {id} is empty or cannot be read")))
    }

    /// Shows the values, returns a token bound to them when the person approves.
    async fn approve(&self, args: Value) -> Answer {
        let fields = &args["fields"];
        let live = async {
            if let Some(failure) = self.unreadable() {
                return Err(failure);
            }
            let mut shot = args["screenshot"].as_str().map(str::to_string);
            if args["screenshot"] == true
                && let Ok(b) = self.shared.browser()
            {
                shot = b.act(&json!({ "do": "screenshot" })).await.ok().and_then(|v| v.as_str().map(str::to_string));
            }
            match self.off_the_clock(self.human("NotApproved")?.approve(fields, shot.as_deref())).await {
                Ok(true) => Ok(json!(format!("approval-{:016x}-{:016x}", fastrand::u64(..), fastrand::u64(..)))),
                Ok(false) => Err(Failure::new("NotApproved", "the person did not approve")),
                Err(e) => Err(Failure::new("NotApproved", e)),
            }
        };
        // The journal keeps the approved values, not the screenshot.
        let token = self.recorded("approve", json!({ "fields": fields }), live).await?;
        self.approvals.borrow_mut().insert(token.as_str().unwrap_or_default().to_string(), false);
        Ok(token)
    }

    /// The gate of the one irreversible step: a token from `approve`, used once. A dry run stops here.
    fn final_step(&self, args: &Value) -> Answer {
        let mut approvals = self.approvals.borrow_mut();
        let used = approvals.get_mut(args["token"].as_str().unwrap_or_default()).ok_or_else(|| Failure::new("NotApproved", "ctx.final needs a token from ctx.approve"))?;
        if *used {
            return Err(Failure::new("NotApproved", "this approval was already used"));
        }
        if self.dry_run.get() {
            return Err(Failure::new("DryRun", "dry run stopped before the final step"));
        }
        *used = true;
        Ok(Value::Null)
    }

    /// Status rules and decoding shared by `http` and `page_fetch`.
    fn finish(mut res: Value, req: &Request, rules: &Rules) -> Answer {
        let status = res["status"].as_u64().unwrap_or(0) as u16;
        let answered = || format!("{} answered {status}", req.url);
        if rules.gone.contains(&status) {
            return Err(Failure::new("Gone", answered()));
        }
        if status >= 400 && !rules.ignore.contains(&status) {
            return Err(Failure::new("HttpStatus", answered()));
        }
        let text = res["text"].as_str().unwrap_or_default();
        match req.decode {
            Decode::Json => res["json"] = serde_json::from_str(text).unwrap_or(Value::Null),
            Decode::Xml | Decode::Rss => res["xml"] = crate::helpers::xml::to_json(text).unwrap_or(Value::Null),
            Decode::Html | Decode::Text => {}
        }
        Ok(res)
    }

    fn parse_request(args: &Value, call: &str) -> Result<(Request, Rules), Failure> {
        let wrong = |e: serde_json::Error| Failure::new("TypeError", format!("ctx.{call}: {e}"));
        Ok((Request::deserialize(&args["req"]).map_err(wrong)?, Rules::deserialize(&args["rules"]).map_err(wrong)?))
    }

    /// Opens a page in the real browser, passing interstitials, and returns its html.
    async fn goto(&self, args: Value) -> Answer {
        let url = self.shared.resolve(args["url"].as_str().unwrap_or_default());
        let timeout = Duration::from_secs(args["timeout"].as_u64().unwrap_or(60));
        let live = async {
            self.shared.pacer.turn().await;
            self.shared.browser()?.goto(&url, timeout).await.map_err(|e| Failure::new("BrowserError", format!("{url}: {e}")))
        };
        let page = self.recorded("goto", args, live).await?;
        let gate = &page["gate"];
        match gate["kind"].as_str() {
            Some("failed") => Err(Failure::new("Blocked", format!("{url}: the challenge was not passed"))),
            Some("walled") if gate["wall"] == "blocked" => Err(Failure::new("Blocked", format!("{url}: the site turns this browser away"))),
            Some("walled") => Err(Failure::new("Blocked", format!("{url}: {} wall", gate["wall"].as_str().unwrap_or("unknown")))),
            Some("unreachable") => Err(Failure::new("NetworkError", format!("{url}: {}", gate["code"].as_str().unwrap_or_default()))),
            _ => Ok(page),
        }
    }

    /// `fetch` inside the browser tab's current origin, with its cookies. Needs a `goto` on that site first.
    async fn page_fetch(&self, args: Value) -> Answer {
        let (req, rules) = Self::parse_request(&args, "page_fetch")?;
        let url = self.shared.resolve(&req.url);
        let body = req.json.as_ref().map(Value::to_string).or_else(|| req.body.clone());
        let mut headers = json!(req.headers);
        if req.json.is_some() {
            headers["content-type"] = json!("application/json");
        }
        let live = async {
            self.shared.pacer.turn().await;
            let res = self.shared.browser()?.fetch(&req.method.to_uppercase(), &url, &headers, body.as_deref()).await.map_err(|e| Failure::new("BrowserError", format!("{url}: {e}")))?;
            if res["status"].is_u64() { Ok(res) } else { Err(Failure::new("NetworkError", format!("{url}: fetch in page failed"))) }
        };
        Self::finish(self.recorded("page_fetch", args, live).await?, &req, &rules)
    }

    async fn http(&self, args: Value) -> Answer {
        let (req, rules) = Self::parse_request(&args, "http")?;
        Self::finish(self.recorded("http", args, self.send(&req, &rules)).await?, &req, &rules)
    }

    /// Sends a request, retrying network errors and the rule's retry and rate limit statuses with backoff.
    async fn send(&self, req: &Request, rules: &Rules) -> Answer {
        let url = self.shared.resolve(&req.url);
        let method = reqwest::Method::from_bytes(req.method.to_uppercase().as_bytes()).unwrap_or(reqwest::Method::GET);
        let mut last = Ok(Value::Null);
        for attempt in 0..4u32 {
            self.shared.pacer.turn().await;
            let mut b = self.shared.client.request(method.clone(), &url).query(&req.query.iter().collect::<Vec<_>>());
            if let Some(name) = &req.auth {
                b = self.shared.authorize(name, b)?;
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
            let mut wait = 1 << attempt;
            match Self::answer(b).await {
                Ok(res) => {
                    let status = res["status"].as_u64().unwrap_or(0) as u16;
                    let limited = (status == 429 && !rules.ignore.contains(&status)) || rules.rate_limited.contains(&status);
                    if !(limited || rules.retry.contains(&status)) {
                        return Ok(res);
                    }
                    if limited {
                        wait = 15 * u64::from(attempt + 1);
                    }
                    // Retry-After is seconds or an HTTP date. Some sites send 0 while they throttle, which says nothing.
                    let after = res["headers"]["retry-after"].as_str().and_then(|v| {
                        v.parse().ok().or_else(|| u64::try_from(chrono::DateTime::parse_from_rfc2822(v).ok()?.timestamp() - chrono::Utc::now().timestamp()).ok())
                    });
                    wait = after.filter(|s| *s > 0).unwrap_or(wait).min(120);
                    last = Ok(res);
                }
                Err(e) if body::too_large(&e) => return Err(Failure::new("TooLarge", format!("{url}: answer larger than {} MB", MAX_RESPONSE >> 20))),
                Err(e) => last = Err(Failure::new("NetworkError", format!("{url}: {e}"))),
            }
            if attempt < 3 {
                tokio::time::sleep(Duration::from_secs(wait)).await;
            }
        }
        last
    }

    async fn answer(request: reqwest::RequestBuilder) -> reqwest::Result<Value> {
        let res = request.send().await?;
        let status = res.status().as_u16();
        let headers: serde_json::Map<String, Value> = res.headers().iter().filter_map(|(k, v)| Some((k.to_string(), json!(v.to_str().ok()?)))).collect();
        Ok(json!({ "status": status, "headers": headers, "text": read_capped(res).await? }))
    }

    fn emit(&self, args: Value) -> Answer {
        let kind = args["type"].as_str().unwrap_or_default();
        if kind.is_empty() || !args["record"].is_object() {
            return Err(Failure::new("TypeError", "ctx.emit(type, record) needs a type name and an object"));
        }
        let stored = match self.shared.records.normalize(kind, args["record"].clone()) {
            Ok(record) => {
                self.records.borrow_mut().push((kind.to_string(), record.clone()));
                record
            }
            Err(why) => {
                eprintln!("{kind} record dropped: {why}");
                Value::Null
            }
        };
        // The journal holds the record as stored, after the app's rules, so replay fails on a changed result but
        // not on a cleanup that only drops coercions the rules already do.
        self.effect("emit", json!({ "type": kind, "record": stored }), || Value::Null)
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

/// Run `flow` from a CommonJS bundle `code` with `arg` (the tenant or the inputs).
pub async fn run(code: &str, flow: &str, arg: &Value, host: Rc<Host>, limits: &Limits) -> anyhow::Result<Outcome> {
    let rt = AsyncRuntime::new()?;
    rt.set_memory_limit(limits.memory_bytes).await;
    rt.set_max_stack_size(1 << 20).await;
    let deadline_ms = host.deadline_ms.clone();
    deadline_ms.store(now_ms() + limits.time.as_millis() as u64, Ordering::Relaxed);
    let deadline = deadline_ms.clone();
    rt.set_interrupt_handler(Some(Box::new(move || now_ms() > deadline.load(Ordering::Relaxed)))).await;
    let context = AsyncContext::full(&rt).await?;

    *host.files.borrow_mut() = arg["files"].as_object().into_iter().flatten()
        .flat_map(|(id, paths)| paths.as_str().unwrap_or_default().lines().map(|p| (id.clone(), p.trim().to_string())))
        .filter(|(_, path)| !path.is_empty())
        .collect();
    let code = code.to_string();
    let flow = flow.to_string();
    let arg = arg.to_string();
    let h = host.clone();
    let run = context.async_with(async |ctx| {
        let setup = || -> rquickjs::Result<()> {
            ctx.eval::<(), _>("globalThis.console = { log() {}, info() {}, warn() {}, error() {}, debug() {} };")?;
            ctx.eval::<(), _>(SES)?;
            // Arguments and answers cross the sandbox border as JSON text.
            let parse = |args: String| serde_json::from_str(&args).unwrap_or(Value::Null);
            let raw = Object::new(ctx.clone())?;
            let calls = h.clone();
            raw.set("call", Function::new(ctx.clone(), Async(move |name: String, args: String| { let h = calls.clone(); async move { envelope(&h.call(&name, parse(args)).await).to_string() } }))?)?;
            raw.set("callSync", Function::new(ctx.clone(), move |name: String, args: String| envelope(&h.call_sync(&name, parse(args))).to_string())?)?;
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
    let timeout = || Failure::new("Timeout", format!("flow exceeded {:?}", limits.time));
    let mut run = std::pin::pin!(run);
    // The deadline moves while a person is asked, so it is looked at again and again.
    let ended = loop {
        let left = deadline_ms.load(Ordering::Relaxed).saturating_sub(now_ms());
        match tokio::time::timeout(Duration::from_millis(left.min(1000)), &mut run).await {
            Err(_) if now_ms() < deadline_ms.load(Ordering::Relaxed) => {}
            ended => break ended,
        }
    };
    let result = match ended {
        // Whatever the flow still waits for is dropped with the runtime.
        Err(_) => Err(timeout()),
        Ok(ended) => {
            let _ = rt.idle().await;
            match ended.map_err(anyhow::Error::from).flatten() {
                Ok(out) => opened(&serde_json::from_str(&out)?),
                // The interrupt handler stops a flow that runs past its time, QuickJS reports that as an engine error.
                Err(_) if now_ms() > deadline_ms.load(Ordering::Relaxed) => Err(timeout()),
                // QuickJS reports an exhausted heap only as a failed job.
                Err(e) if e.to_string().contains("queued job") => Err(Failure::new("EngineError", format!("{e}, most likely the sandbox memory limit (limits.memory_mb)"))),
                Err(e) => Err(Failure::new("EngineError", e)),
            }
        }
    };
    Ok(Outcome { records: host.take_records(), journal: host.journal.take(), result, unused: host.journal.leftover() })
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

static SECRET: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"\{\{\s*secrets\.([A-Za-z0-9_]+)\s*\}\}").unwrap());

/// Fills `{{ secrets.name }}` from the environment variable `SITEDRIVER_SECRET_NAME`.
fn secret(template: &str) -> Result<String, Failure> {
    let mut missing = None;
    let out = SECRET.replace_all(template, |c: &regex::Captures| {
        let var = format!("SITEDRIVER_SECRET_{}", c[1].to_uppercase());
        std::env::var(&var).unwrap_or_else(|_| {
            missing = Some(var);
            String::new()
        })
    });
    match missing {
        Some(var) => Err(Failure::new("AuthError", format!("{var} is not set"))),
        None => Ok(out.into_owned()),
    }
}
