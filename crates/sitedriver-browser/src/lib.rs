//! Real Chrome for the pages plain HTTP cannot read, with a general challenge pass.
//!
//! Two rules make Cloudflare let us through, found by diffing CDP traffic against rebrowser-puppeteer:
//! nothing is ever read in the page's main world (Cloudflare watches its own objects and the token field there),
//! and clicks are three raw mouse events with `buttons` set, the way a real mouse reports them.

mod detect;

use anyhow::{Context, Result};
use chromey::cdp::browser_protocol::dom::{GetDocumentParams, QuerySelectorParams, SetFileInputFilesParams};
use chromey::cdp::browser_protocol::input::{DispatchKeyEventParams, DispatchKeyEventType, DispatchMouseEventParams, DispatchMouseEventType, MouseButton};
use chromey::cdp::browser_protocol::page::{CaptureScreenshotFormat, CaptureScreenshotParams, CreateIsolatedWorldParams};
use chromey::cdp::browser_protocol::target::{CloseTargetParams, CreateTargetParams};
use chromey::cdp::js_protocol::runtime::EvaluateParams;
use futures::StreamExt;
use serde::Serialize;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub use detect::Wall;

#[derive(Debug, Clone)]
pub struct Config {
    /// `SITEDRIVER_CHROME`, else the first Chrome, Chromium or Brave found on this machine.
    pub chrome: PathBuf,
    /// `SITEDRIVER_PROFILE`, else one folder per egress under `~/.cache/sitedriver`, because the `cf_clearance`
    /// it keeps is bound to the exit IP and user agent.
    pub profile_dir: PathBuf,
    /// `SITEDRIVER_PROXY`, for example a VPN container's HTTP proxy.
    pub proxy: Option<String>,
    /// `SITEDRIVER_DISPLAY`, else the virtual screen :99. Cloudflare fails every headless run.
    pub display: String,
    /// `SITEDRIVER_LANG`, else de-DE.
    pub lang: String,
    /// `SITEDRIVER_CHROME_ARGS`, extra flags separated by spaces, for example `--no-sandbox` inside a container.
    pub extra_args: Vec<String>,
    /// `SITEDRIVER_DEBUG_PORT`, opens the DevTools port so a person can drive the window, for a one time sign in.
    pub debug_port: Option<u16>,
    /// `SITEDRIVER_CDP_URL`, a running browser to use instead of launching one, for example `http://browser:9223`.
    pub connect: Option<String>,
    pub window: (u32, u32),
}

const CHROMES: &[&str] = &["google-chrome-stable", "google-chrome", "chromium", "chromium-browser", "brave", "brave-browser"];

/// The first browser binary on PATH, then the usual macOS install locations.
pub fn find_chrome() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let on_path = CHROMES.iter().find_map(|name| std::env::split_paths(&path).map(|dir| dir.join(name)).find(|p| p.is_file()));
    on_path.or_else(|| {
        ["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/Applications/Chromium.app/Contents/MacOS/Chromium"]
            .into_iter()
            .map(PathBuf::from)
            .find(|p| p.is_file())
    })
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let connect = var("SITEDRIVER_CDP_URL");
        let chrome = match var("SITEDRIVER_CHROME").map(PathBuf::from).or_else(find_chrome) {
            Some(c) => c,
            None if connect.is_some() => PathBuf::new(),
            None => anyhow::bail!("no Chrome, Chromium or Brave found, set SITEDRIVER_CHROME or SITEDRIVER_CDP_URL"),
        };
        let proxy = var("SITEDRIVER_PROXY");
        let cache = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(".cache/sitedriver");
        let egress = proxy.as_deref().map(|p| format!("browser-profile-{}", p.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect::<String>()));
        Ok(Self {
            chrome,
            profile_dir: var("SITEDRIVER_PROFILE").map(PathBuf::from).unwrap_or_else(|| cache.join(egress.as_deref().unwrap_or("browser-profile"))),
            proxy,
            display: var("SITEDRIVER_DISPLAY").unwrap_or_else(|| ":99".into()),
            lang: var("SITEDRIVER_LANG").unwrap_or_else(|| "de-DE".into()),
            extra_args: var("SITEDRIVER_CHROME_ARGS").map(|a| a.split_whitespace().map(str::to_string).collect()).unwrap_or_default(),
            debug_port: var("SITEDRIVER_DEBUG_PORT").and_then(|p| p.parse().ok()),
            connect,
            window: (1366, 900),
        })
    }
}

/// What happened on the way to the page.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Gate {
    /// No challenge showed up.
    Open,
    /// An interstitial was passed, by clicking the Turnstile checkbox or by waiting out a proof of work.
    Passed { clicks: u32, secs: u64 },
    /// The interstitial was still there at the deadline.
    Failed { clicks: u32 },
    /// A wall we do not solve (image captchas and other vendors).
    Walled { wall: Wall },
    /// Chrome showed its own network error page. `ERR_HTTP2_PROTOCOL_ERROR` or a reset right after a fresh
    /// exit IP usually means Akamai dropped that IP, any other code is a plain network problem.
    Unreachable { code: String },
}

#[derive(Debug, Clone, Serialize)]
pub struct Visit {
    pub url: String,
    pub title: String,
    pub html: String,
    pub gate: Gate,
    pub secs: u64,
}

pub struct Browser {
    inner: chromey::Browser,
    handler: tokio::task::JoinHandle<()>,
}

/// Flags of a normal Chrome. chromey's defaults add `--enable-automation`, `--disable-ipc-flooding-protection` and
/// `--disable-popup-blocking`, which pages can notice, so they are replaced wholesale.
const ARGS: &[&str] = &[
    "--no-first-run",
    "--no-default-browser-check",
    "--password-store=basic",
    "--use-mock-keychain",
    "--disable-blink-features=AutomationControlled",
    "--disable-dev-shm-usage",
    "--disable-breakpad",
    "--disable-background-timer-throttling",
    "--disable-backgrounding-occluded-windows",
    "--disable-renderer-backgrounding",
];

impl Browser {
    /// Connects to `cfg.connect` when set, else launches Chrome with the profile.
    pub async fn launch(cfg: &Config) -> Result<Self> {
        if let Some(url) = &cfg.connect {
            return Self::connect(url).await;
        }
        for lock in ["SingletonLock", "SingletonSocket", "SingletonCookie"] {
            let _ = std::fs::remove_file(cfg.profile_dir.join(lock));
        }
        let mut b = chromey::BrowserConfig::builder()
            .chrome_executable(&cfg.chrome)
            .user_data_dir(&cfg.profile_dir)
            .disable_default_args()
            .args(ARGS.iter().copied())
            .arg(format!("--lang={}", cfg.lang))
            .headless_mode(chromey::browser::HeadlessMode::False)
            .window_size(cfg.window.0, cfg.window.1)
            .viewport(None)
            .env("DISPLAY", cfg.display.clone());
        if let Some(p) = &cfg.proxy {
            b = b.arg(format!("--proxy-server={p}"));
        }
        for a in &cfg.extra_args {
            b = b.arg(a.clone());
        }
        if let Some(port) = cfg.debug_port {
            b = b.port(port);
        }
        let (inner, mut handler) = chromey::Browser::launch(b.build().map_err(anyhow::Error::msg)?).await.context("launch chrome")?;
        let handler = tokio::spawn(async move {
            while let Some(ev) = handler.next().await {
                if ev.is_err() {
                    break;
                }
            }
        });
        Ok(Self { inner, handler })
    }

    /// Chrome answers DevTools only for an IP or localhost in the Host header, so the host is resolved to an IP.
    /// Its `webSocketDebuggerUrl` then names that same address, which chromey reads from `/json/version`.
    async fn connect(url: &str) -> Result<Self> {
        let parsed = reqwest::Url::parse(url).with_context(|| format!("SITEDRIVER_CDP_URL {url}"))?;
        let host = parsed.host_str().context("SITEDRIVER_CDP_URL needs a host")?;
        let port = parsed.port_or_known_default().unwrap_or(9222);
        let addr = tokio::net::lookup_host((host, port)).await?.next().with_context(|| format!("cannot resolve {host}"))?;
        let (inner, mut handler) = chromey::Browser::connect(format!("http://{addr}")).await.context("connect to the browser")?;
        let handler = tokio::spawn(async move {
            while let Some(ev) = handler.next().await {
                if ev.is_err() {
                    break;
                }
            }
        });
        Ok(Self { inner, handler })
    }

    /// One tab for a flow run. It stays open between calls, so cookies and a passed challenge carry over.
    pub async fn tab(&self) -> Result<Tab> {
        // A window of its own, not a tab: Chrome hardly renders a background tab, so Turnstile and lazy pages stall
        // when two runs share one window.
        let mut target = CreateTargetParams::new("about:blank");
        target.new_window = Some(true);
        Ok(Tab { page: self.inner.new_page(target).await?, mouse: std::sync::Mutex::new((40.0 + fastrand::f64() * 200.0, 40.0 + fastrand::f64() * 120.0)) })
    }

    /// Ends this connection and leaves the browser running, for browsers reached with `SITEDRIVER_CDP_URL`.
    pub fn disconnect(self) {
        self.handler.abort();
    }

    pub async fn close(self) -> Result<()> {
        self.inner.close().await?;
        let _ = self.handler.await;
        Ok(())
    }
}

pub struct Tab {
    page: chromey::Page,
    /// Where the mouse is, so the next click moves from here instead of jumping.
    mouse: std::sync::Mutex<(f64, f64)>,
}

impl Tab {
    /// Navigates to `url`, gets past an interstitial if one shows up, and reads the page. One retry when Chrome
    /// could not reach the site at all, a proxy exit hiccups now and then.
    pub async fn goto(&self, url: &str, deadline: Duration) -> Result<Visit> {
        let first = self.goto_once(url, deadline).await;
        if !matches!(first.gate, Gate::Unreachable { .. }) {
            return Ok(first);
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
        Ok(self.goto_once(url, deadline).await)
    }

    async fn goto_once(&self, url: &str, deadline: Duration) -> Visit {
        let started = Instant::now();
        let _ = tokio::time::timeout(deadline, self.page.goto(url)).await;
        let gate = pass(&self.page, deadline.saturating_sub(started.elapsed())).await;
        // A passed challenge reloads into the real page, give it a moment to render.
        if matches!(gate, Gate::Passed { .. }) {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        let read = iso_eval(&self.page, "({ title: document.title, html: document.documentElement ? document.documentElement.outerHTML : '' })").await;
        Visit {
            url: self.page.url().await.ok().flatten().unwrap_or_else(|| url.to_string()),
            title: read["title"].as_str().unwrap_or_default().to_string(),
            html: read["html"].as_str().unwrap_or_default().to_string(),
            gate,
            secs: started.elapsed().as_secs(),
        }
    }

    /// `fetch` from inside the current page's origin with its cookies, for the JSON a site's own frontend reads.
    /// Runs in an isolated world like every other read.
    pub async fn fetch(&self, method: &str, url: &str, headers: &serde_json::Value, body: Option<&str>) -> serde_json::Value {
        let init = serde_json::json!({ "method": method, "headers": headers, "body": body, "credentials": "include" });
        let expression = format!(
            "fetch({}, {}).then(async (r) => ({{ status: r.status, headers: Object.fromEntries(r.headers.entries()), text: await r.text() }}))",
            serde_json::Value::String(url.to_string()),
            init
        );
        iso_eval_async(&self.page, &expression).await
    }

    /// One input or read on the current page, `action.do` names it. Targets are a CSS selector, `text=` plus
    /// visible text, or a ranked list of both, the first visible match wins. Input goes in as real mouse and key
    /// events, reads and DOM changes through an isolated world.
    pub async fn act(&self, action: &Value) -> std::result::Result<Value, String> {
        let page = &self.page;
        let target = &action["target"];
        match action["do"].as_str().unwrap_or_default() {
            "click" => {
                let at = self.locate(target, false).await?;
                self.glide(at).await;
                click(page, at.0, at.1).await;
                settle().await;
                Ok(Value::Null)
            }
            "fill" => {
                let at = self.locate(target, true).await?;
                self.glide(at).await;
                click(page, at.0, at.1).await;
                // `locate` with `select` selected the old value, Backspace removes it like a person would.
                key(page, "Backspace", "Backspace", 8, None).await;
                for c in action["value"].as_str().unwrap_or_default().chars() {
                    let text = c.to_string();
                    key(page, &text, "", 0, Some(&text)).await;
                    // People type in bursts: short gaps, a longer one after a word now and then.
                    let pause = if c == ' ' && fastrand::u8(0..4) == 0 { 180 + fastrand::u64(0..260) } else { 35 + fastrand::u64(0..90) };
                    tokio::time::sleep(Duration::from_millis(pause)).await;
                }
                Ok(Value::Null)
            }
            "choose" => {
                let expression = format!("(() => {{ {LOCATE}; return (() => {{ const el = locate({target}, false); if (!el) return {{ error: 'no element' }}; if (el.tagName !== 'SELECT') return {{ error: 'not a select' }}; const want = {value}; const o = [...el.options].find((o) => o.value === want) || [...el.options].find((o) => o.textContent.trim() === want); if (!o) return {{ error: 'no option ' + want }}; el.value = o.value; el.dispatchEvent(new Event('input', {{ bubbles: true }})); el.dispatchEvent(new Event('change', {{ bubbles: true }})); return {{ ok: o.textContent.trim() }}; }})(); }})()", target = target, value = action["value"]);
                answer(iso_eval(page, &expression).await)
            }
            "upload" => {
                let css = target.as_str().ok_or("upload needs one CSS selector")?;
                let files: Vec<String> = action["files"].as_array().map(|a| a.iter().filter_map(|f| f.as_str().map(str::to_string)).collect()).unwrap_or_default();
                let root = page.execute(GetDocumentParams::default()).await.map_err(|e| e.to_string())?.result.root.node_id;
                let node = page.execute(QuerySelectorParams::new(root, css)).await.map_err(|e| e.to_string())?.result.node_id;
                let mut set = SetFileInputFilesParams::new(files);
                set.node_id = Some(node);
                page.execute(set).await.map_err(|e| format!("upload: {e}"))?;
                Ok(Value::Null)
            }
            "visible" => Ok(json!(self.locate(target, false).await.is_ok())),
            "wait" => {
                let timeout = Duration::from_secs(action["timeout"].as_u64().unwrap_or(20));
                let expression = format!("(() => {{ {LOCATE}; return (() => {{ const w = {w}; if (w.css && !locate(w.css, false)) return false; if (w.text && ![].concat(w.text).some((t) => document.body.innerText.includes(t))) return false; if (w.url && ![].concat(w.url).some((u) => location.href.includes(u))) return false; if (w.gone && locate(w.gone, false)) return false; return true; }})(); }})()", w = action);
                let started = Instant::now();
                if let Some(ms) = action["ms"].as_u64() {
                    tokio::time::sleep(Duration::from_millis(ms.min(60_000))).await;
                }
                while started.elapsed() < timeout {
                    if iso_eval(page, &expression).await == Value::Bool(true) {
                        return Ok(Value::Null);
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                Err(format!("waited {}s for {}", timeout.as_secs(), action))
            }
            "read" => {
                let read = iso_eval(page, "({ url: location.href, title: document.title, html: document.documentElement ? document.documentElement.outerHTML : '' })").await;
                Ok(read)
            }
            "eval" => {
                let code = action["code"].as_str().unwrap_or_default();
                if action["world"].as_str() == Some("main") {
                    if detect::read(page).await.challenge {
                        return Err("main world access is refused while a bot challenge is on the page".into());
                    }
                    let eval = EvaluateParams::builder().expression(code).return_by_value(true).await_promise(true).build().map_err(|e| e.to_string())?;
                    return Ok(page.execute(eval).await.map_err(|e| e.to_string())?.result.result.value.clone().unwrap_or(Value::Null));
                }
                Ok(iso_eval_async(page, code).await)
            }
            "screenshot" => {
                let shot = CaptureScreenshotParams::builder().format(CaptureScreenshotFormat::Png).build();
                let data = page.execute(shot).await.map_err(|e| e.to_string())?.result.data.clone();
                Ok(json!(AsRef::<str>::as_ref(&data)))
            }
            other => Err(format!("unknown page action {other:?}")),
        }
    }

    /// Moves the mouse to `to` along a slightly bent path that speeds up and slows down, as a hand does. An agent
    /// whose cursor jumps from click to click is told apart from people by that alone.
    async fn glide(&self, to: (f64, f64)) {
        let from = *self.mouse.lock().unwrap();
        let distance = ((to.0 - from.0).powi(2) + (to.1 - from.1).powi(2)).sqrt();
        let steps = (distance / 25.0).clamp(6.0, 40.0) as usize;
        let bend = (fastrand::f64() - 0.5) * distance * 0.25;
        let (nx, ny) = if distance > 0.0 { (-(to.1 - from.1) / distance, (to.0 - from.0) / distance) } else { (0.0, 0.0) };
        for i in 1..=steps {
            let t = i as f64 / steps as f64;
            let eased = t * t * (3.0 - 2.0 * t);
            let arc = (std::f64::consts::PI * t).sin() * bend;
            let x = from.0 + (to.0 - from.0) * eased + nx * arc + (fastrand::f64() - 0.5);
            let y = from.1 + (to.1 - from.1) * eased + ny * arc + (fastrand::f64() - 0.5);
            if let Ok(e) = DispatchMouseEventParams::builder().r#type(DispatchMouseEventType::MouseMoved).x(x).y(y).button(MouseButton::None).buttons(0).modifiers(0).build() {
                let _ = self.page.execute(e).await;
            }
            tokio::time::sleep(Duration::from_millis(8 + fastrand::u64(0..10))).await;
        }
        *self.mouse.lock().unwrap() = to;
    }

    /// Scrolls the first visible match into the middle of the window and returns its center. `select` also focuses
    /// it and selects its text, for typing over a value.
    async fn locate(&self, target: &Value, select: bool) -> std::result::Result<(f64, f64), String> {
        let expression = format!("(() => {{ {LOCATE}; return (() => {{ const el = locate({target}, {select}); if (!el) return null; const r = el.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]; }})(); }})()");
        let at = iso_eval(&self.page, &expression).await;
        match (at[0].as_f64(), at[1].as_f64()) {
            (Some(x), Some(y)) => Ok((x, y)),
            _ => Err(format!("no visible element for {target}")),
        }
    }

    pub async fn close(self) {
        // Page.close runs the page's unload hooks and is ignored by some sites, Target.closeTarget removes the tab.
        let _ = self.page.execute(CloseTargetParams::new(self.page.target_id().clone())).await;
    }
}

/// Like `iso_eval`, but awaits the promise the expression returns.
pub async fn iso_eval_async(page: &chromey::Page, expression: &str) -> serde_json::Value {
    eval_in_world(page, expression, true).await
}

/// The only way this crate reads a page. A fresh isolated world shares the DOM but none of the page's JavaScript,
/// so page scripts cannot observe or hook the read.
pub async fn iso_eval(page: &chromey::Page, expression: &str) -> serde_json::Value {
    eval_in_world(page, expression, false).await
}

async fn eval_in_world(page: &chromey::Page, expression: &str, await_promise: bool) -> serde_json::Value {
    let Ok(Some(frame)) = page.mainframe().await else { return serde_json::Value::Null };
    let Ok(world) = CreateIsolatedWorldParams::builder().frame_id(frame).world_name("w").grant_univeral_access(true).build() else {
        return serde_json::Value::Null;
    };
    let Ok(created) = page.execute(world).await else { return serde_json::Value::Null };
    let Ok(eval) = EvaluateParams::builder().expression(expression).context_id(created.execution_context_id).return_by_value(true).await_promise(await_promise).build() else {
        return serde_json::Value::Null;
    };
    match page.execute(eval).await {
        Ok(r) => r.result.result.value.clone().unwrap_or(serde_json::Value::Null),
        Err(_) => serde_json::Value::Null,
    }
}

/// A left click as a real mouse reports it: move, press with `buttons: 1`, release with `buttons: 0`.
pub async fn click(page: &chromey::Page, x: f64, y: f64) {
    let ev = |t: DispatchMouseEventType, button: MouseButton, buttons: i64| {
        DispatchMouseEventParams::builder().r#type(t).x(x).y(y).button(button).buttons(buttons).click_count(1).modifiers(0).build()
    };
    for (t, button, buttons, pause) in [
        (DispatchMouseEventType::MouseMoved, MouseButton::None, 0, 80),
        (DispatchMouseEventType::MousePressed, MouseButton::Left, 1, 90),
        (DispatchMouseEventType::MouseReleased, MouseButton::Left, 0, 0),
    ] {
        if let Ok(e) = ev(t, button, buttons) {
            let _ = page.execute(e).await;
        }
        tokio::time::sleep(Duration::from_millis(pause)).await;
    }
}

/// The target finder every action shares, evaluated in an isolated world.
const LOCATE: &str = r#"const shown = (el) => { const r = el.getBoundingClientRect(); const s = getComputedStyle(el); return r.width > 0 && r.height > 0 && s.visibility !== 'hidden' && s.display !== 'none'; };
const byText = (text) => { const want = text.trim().toLowerCase(); const all = [...document.querySelectorAll('a, button, label, summary, option, li, [role], input[type=submit], input[type=button], span, div, p, h1, h2, h3')].filter(shown); const label = (el) => (el.value && el.tagName === 'INPUT' ? el.value : el.innerText || '').trim().toLowerCase(); return all.find((el) => label(el) === want) || all.filter((el) => label(el).includes(want)).sort((a, b) => label(a).length - label(b).length)[0]; };
const locate = (target, select) => { for (const t of [].concat(target)) { const el = typeof t !== 'string' ? null : t.startsWith('text=') ? byText(t.slice(5)) : [...document.querySelectorAll(t)].find(shown); if (el) { el.scrollIntoView({ block: 'center', inline: 'center' }); if (select) { el.focus(); if (el.select) el.select(); } return el; } } return null; }"#;

/// An action's isolated world answer, `{ error }` or `{ ok }`.
fn answer(v: Value) -> std::result::Result<Value, String> {
    match v.get("error").and_then(Value::as_str) {
        Some(e) => Err(e.to_string()),
        None => Ok(v.get("ok").cloned().unwrap_or(Value::Null)),
    }
}

/// A page needs a moment after a click to react, navigate or open what was clicked.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(400 + fastrand::u64(0..300))).await;
}

/// One key press as a keyboard reports it. With `text` it types that character.
async fn key(page: &chromey::Page, key: &str, code: &str, vk: i64, text: Option<&str>) {
    let ev = |t: DispatchKeyEventType| {
        let down = t == DispatchKeyEventType::KeyDown;
        let mut b = DispatchKeyEventParams::builder().r#type(t).key(key).code(code).windows_virtual_key_code(vk);
        if let Some(text) = text.filter(|_| down) {
            b = b.text(text).unmodified_text(text);
        }
        b.build()
    };
    for t in [DispatchKeyEventType::KeyDown, DispatchKeyEventType::KeyUp] {
        if let Ok(e) = ev(t) {
            let _ = page.execute(e).await;
        }
    }
}

/// Waits on the challenge instead of reloading it (a reload starts a new one), clicking the Turnstile checkbox
/// whenever it is shown.
async fn pass(page: &chromey::Page, deadline: Duration) -> Gate {
    let started = Instant::now();
    let mut clicks = 0;
    let mut last_click: Option<Instant> = None;
    let mut saw_challenge = false;
    while started.elapsed() < deadline {
        let state = detect::read(page).await;
        if let Some(code) = state.net_error {
            return Gate::Unreachable { code };
        }
        if let Some(wall) = state.wall {
            return Gate::Walled { wall };
        }
        if !state.challenge {
            if state.ready {
                return if saw_challenge { Gate::Passed { clicks, secs: started.elapsed().as_secs() } } else { Gate::Open };
            }
        } else {
            saw_challenge = true;
            if let Some((x, y)) = state.checkbox
                && last_click.is_none_or(|t| t.elapsed() > Duration::from_secs(10)) {
                    click(page, x, y).await;
                    clicks += 1;
                    last_click = Some(Instant::now());
                }
        }
        tokio::time::sleep(Duration::from_millis(1000)).await;
    }
    if saw_challenge { Gate::Failed { clicks } } else { Gate::Open }
}
