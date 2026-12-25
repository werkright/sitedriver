//! Real Chrome for the pages plain HTTP cannot read, with a general challenge pass.
//!
//! Two rules make Cloudflare let us through, found by diffing CDP traffic against rebrowser-puppeteer:
//! nothing is ever read in the page's main world (Cloudflare watches its own objects and the token field there),
//! and clicks are three raw mouse events with `buttons` set, the way a real mouse reports them.

mod detect;
mod pipe;

use anyhow::{Context, Result};
use chromey::cdp::browser_protocol::dom::SetFileInputFilesParams;
use chromey::cdp::browser_protocol::emulation::SetFocusEmulationEnabledParams;
use chromey::cdp::browser_protocol::input::{DispatchKeyEventParams, DispatchKeyEventType, DispatchMouseEventParams, DispatchMouseEventType, MouseButton};
use chromey::cdp::browser_protocol::page::{
    CaptureScreenshotFormat, CaptureScreenshotParams, CreateIsolatedWorldParams, DialogType, EventJavascriptDialogOpening, HandleJavaScriptDialogParams,
};
use chromey::cdp::browser_protocol::target::{CloseTargetParams, CreateTargetParams};
use chromey::cdp::js_protocol::runtime::{EvaluateParams, RemoteObjectId};
use chromey::detection::{DetectionOptions, default_executable};
use chromey::layout::Point;
use futures::StreamExt;
use serde::Serialize;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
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

impl Config {
    pub fn from_env() -> Result<Self> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let connect = var("SITEDRIVER_CDP_URL");
        let chrome = match var("SITEDRIVER_CHROME").map(PathBuf::from).or_else(|| default_executable(DetectionOptions { msedge: false, ..Default::default() }).ok()) {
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
    chrome: Chrome,
}

enum Chrome {
    /// Started here and driven over a pipe.
    Piped(std::process::Child),
    /// Started here with a DevTools port, for a person who drives the window too.
    Port,
    /// Somebody else's browser reached over CDP.
    Foreign,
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
        let mut args: Vec<String> = ARGS.iter().map(|a| a.to_string()).collect();
        args.push(format!("--lang={}", cfg.lang));
        args.extend(cfg.proxy.iter().map(|p| format!("--proxy-server={p}")));
        args.extend(cfg.extra_args.iter().cloned());
        let Some(port) = cfg.debug_port else {
            args.push(format!("--user-data-dir={}", cfg.profile_dir.display()));
            args.push(format!("--window-size={},{}", cfg.window.0, cfg.window.1));
            let (mut child, url) = pipe::launch(&cfg.chrome, &args, &cfg.display).await?;
            let config = chromey::handler::HandlerConfig { viewport: None, ..Default::default() };
            return match chromey::Browser::connect_with_config(url, config).await {
                Ok((inner, handler)) => Ok(Self::driven(inner, handler, Chrome::Piped(child))),
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    Err(e).context("connect to the launched Chrome")
                }
            };
        };
        let config = chromey::BrowserConfig::builder()
            .chrome_executable(&cfg.chrome)
            .user_data_dir(&cfg.profile_dir)
            .disable_default_args()
            .args(args)
            .headless_mode(chromey::browser::HeadlessMode::False)
            .window_size(cfg.window.0, cfg.window.1)
            .viewport(None)
            .env("DISPLAY", cfg.display.clone())
            .port(port);
        let (inner, handler) = chromey::Browser::launch(config.build().map_err(anyhow::Error::msg)?).await.context("launch chrome")?;
        Ok(Self::driven(inner, handler, Chrome::Port))
    }

    /// chromey answers nothing until something polls its handler.
    fn driven(inner: chromey::Browser, handler: chromey::Handler, chrome: Chrome) -> Self {
        let handler = tokio::spawn(handler.take_while(|ev| std::future::ready(ev.is_ok())).for_each(|_| std::future::ready(())));
        Self { inner, handler, chrome }
    }

    /// Chrome answers DevTools only for an IP or localhost in the Host header, so the host is resolved to an IP.
    /// Its `webSocketDebuggerUrl` then names that same address, which chromey reads from `/json/version`.
    async fn connect(url: &str) -> Result<Self> {
        let parsed = reqwest::Url::parse(url).with_context(|| format!("SITEDRIVER_CDP_URL {url}"))?;
        let host = parsed.host_str().context("SITEDRIVER_CDP_URL needs a host")?;
        let port = parsed.port_or_known_default().unwrap_or(9222);
        let addr = tokio::net::lookup_host((host, port)).await?.next().with_context(|| format!("cannot resolve {host}"))?;
        let (inner, handler) = chromey::Browser::connect(format!("http://{addr}")).await.context("connect to the browser")?;
        Ok(Self::driven(inner, handler, Chrome::Foreign))
    }

    /// One tab for a flow run. It stays open between calls, so cookies and a passed challenge carry over.
    pub async fn tab(&self) -> Result<Tab> {
        // A window of its own, not a tab: Chrome hardly renders a background tab, so Turnstile and lazy pages stall
        // when two runs share one window.
        let mut target = CreateTargetParams::new("about:blank");
        target.new_window = Some(true);
        let page = self.inner.new_page(target).await?;
        page.move_mouse(Point::new(40.0 + fastrand::f64() * 200.0, 40.0 + fastrand::f64() * 120.0)).await?;
        // Menus close when their window loses the focus, and only one window on a screen has it.
        page.execute(SetFocusEmulationEnabledParams::new(true)).await?;
        let said = Arc::new(Mutex::new(None));
        tokio::spawn(answer_dialogs(page.clone(), page.event_listener().await?, said.clone()));
        Ok(Tab { page, said })
    }

    /// Quits a Chrome `launch` started and waits for it, killed it would lose the cookies of its last half minute and
    /// with them a sign in. A browser reached with `SITEDRIVER_CDP_URL` keeps running, only the connection ends.
    pub async fn close(mut self) {
        const QUIT: Duration = Duration::from_secs(10);
        match &mut self.chrome {
            Chrome::Foreign => {}
            Chrome::Port => {
                if self.inner.close().await.is_ok() {
                    let _ = tokio::time::timeout(QUIT, self.inner.wait()).await;
                }
            }
            Chrome::Piped(child) => {
                // Its answer can get lost, Chrome closes the pipe while it quits.
                let _ = tokio::time::timeout(QUIT, self.inner.close()).await;
                let asked = Instant::now();
                while asked.elapsed() < QUIT && matches!(child.try_wait(), Ok(None)) {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    }
}

impl Drop for Browser {
    /// Ends the connection, a Chrome on the pipe quits with it and is collected in the background.
    fn drop(&mut self) {
        self.handler.abort();
        if let Chrome::Piped(mut child) = std::mem::replace(&mut self.chrome, Chrome::Foreign) {
            std::thread::spawn(move || child.wait());
        }
    }
}

/// A page stands still until its dialog is answered. Alerts and leaving the page are confirmed, a question is not.
async fn answer_dialogs(page: chromey::Page, mut dialogs: chromey::listeners::EventStream<EventJavascriptDialogOpening>, said: Arc<Mutex<Option<String>>>) {
    while let Some(dialog) = dialogs.next().await {
        let _ = page.execute(HandleJavaScriptDialogParams::new(matches!(dialog.r#type, DialogType::Alert | DialogType::Beforeunload))).await;
        *said.lock().unwrap_or_else(PoisonError::into_inner) = Some(dialog.message.clone());
    }
}

pub struct Tab {
    page: chromey::Page,
    /// The text of the page's last dialog.
    said: Arc<Mutex<Option<String>>>,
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
        let read = script(&self.page, "read()").await;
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
    pub async fn fetch(&self, method: &str, url: &str, headers: &Value, body: Option<&str>) -> Value {
        let init = json!({ "method": method, "headers": headers, "body": body, "credentials": "include" });
        script(&self.page, &format!("fetch({}, {init})", json!(url))).await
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
                page.move_mouse_smooth(at).await.map_err(|e| e.to_string())?;
                click(page, at).await;
                settle().await;
                Ok(Value::Null)
            }
            "fill" => {
                let value = action["value"].as_str().unwrap_or_default();
                let lines = match script(page, &format!("place({target}, {})", json!(value))).await.as_str() {
                    Some("set") => return Ok(Value::Null),
                    Some("lines") => true,
                    Some("line" | "none") | None => false,
                    Some(why) => return Err(why.to_string()),
                };
                let at = self.locate(target, false).await?;
                page.move_mouse_smooth(at).await.map_err(|e| e.to_string())?;
                click(page, at).await;
                // Selected only now, the click would undo it. Backspace removes the old value like a person would.
                self.locate(target, true).await?;
                key(page, "Backspace", "Backspace", 8, None).await;
                for c in value.replace("\r\n", "\n").chars() {
                    match c {
                        '\n' if lines => key(page, "Enter", "Enter", 13, Some("\r")).await,
                        // As keys these leave the field, and Enter in a one line field submits the form.
                        c if c.is_control() => key(page, " ", "", 0, Some(" ")).await,
                        c => key(page, &c.to_string(), "", 0, Some(&c.to_string())).await,
                    }
                    // People type in bursts: short gaps, a longer one after a word now and then.
                    let pause = if c == ' ' && fastrand::u8(0..4) == 0 { 180 + fastrand::u64(0..260) } else { 35 + fastrand::u64(0..90) };
                    tokio::time::sleep(Duration::from_millis(pause)).await;
                }
                Ok(Value::Null)
            }
            "choose" => {
                let chosen = script(page, &format!("choose({target}, {})", action["value"])).await;
                match chosen.as_str() {
                    Some(why) => Err(why.to_string()),
                    None => Ok(chosen["chosen"].clone()),
                }
            }
            "upload" => {
                let css = target.as_str().ok_or("upload needs one CSS selector")?;
                let files: Vec<String> = action["files"].as_array().map(|a| a.iter().filter_map(|f| f.as_str().map(str::to_string)).collect()).unwrap_or_default();
                let input = iso_object(page, &format!("{}.first({})", PAGE.trim_end(), json!(css))).await.ok_or_else(|| format!("no element for {css}"))?;
                let mut set = SetFileInputFilesParams::new(files);
                set.object_id = Some(input);
                page.execute(set).await.map_err(|e| format!("upload: {e}"))?;
                Ok(Value::Null)
            }
            "visible" => Ok(json!(self.locate(target, false).await.is_ok())),
            "wait" => {
                let timeout = Duration::from_secs(action["timeout"].as_u64().unwrap_or(20));
                let reached = format!("reached({action})");
                let started = Instant::now();
                if let Some(ms) = action["ms"].as_u64() {
                    tokio::time::sleep(Duration::from_millis(ms.min(60_000))).await;
                }
                while started.elapsed() < timeout {
                    if script(page, &reached).await == true {
                        return Ok(Value::Null);
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                let said = self.said.lock().unwrap_or_else(PoisonError::into_inner).take();
                Err(format!("waited {}s for {action}{}", timeout.as_secs(), said.map(|s| format!(", the page said: {s}")).unwrap_or_default()))
            }
            "read" => {
                let started = Instant::now();
                loop {
                    let read = script(page, "read()").await;
                    if !read.is_null() || started.elapsed() > CHANGING {
                        return Ok(read);
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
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
                Ok(iso_eval(page, code).await)
            }
            "screenshot" => {
                let shot = CaptureScreenshotParams::builder().format(CaptureScreenshotFormat::Png).build();
                let data = page.execute(shot).await.map_err(|e| e.to_string())?.result.data.clone();
                Ok(json!(AsRef::<str>::as_ref(&data)))
            }
            other => Err(format!("unknown page action {other:?}")),
        }
    }

    /// Scrolls the first visible match into the middle of the window and returns its center. `select` also focuses
    /// it and selects its text, for typing over a value.
    async fn locate(&self, target: &Value, select: bool) -> std::result::Result<Point, String> {
        let at = script(&self.page, &format!("center({target}, {select})")).await;
        at[0].as_f64().zip(at[1].as_f64()).map(|(x, y)| Point::new(x, y)).ok_or_else(|| format!("no visible element for {target}"))
    }

    pub async fn close(self) {
        // Page.close runs the page's unload hooks and is ignored by some sites, Target.closeTarget removes the tab.
        let _ = self.page.execute(CloseTargetParams::new(self.page.target_id().clone())).await;
    }
}

/// What the actions run in the page, an expression that evaluates to its functions.
const PAGE: &str = include_str!("page.js");

/// Calls one of the functions in `page.js`, `call` is its name with the arguments as JSON.
async fn script(page: &chromey::Page, call: &str) -> Value {
    iso_eval(page, &format!("{}.{call}", PAGE.trim_end())).await
}

/// The only way this crate reads a page. A fresh isolated world shares the DOM but none of the page's JavaScript,
/// so page scripts cannot observe or hook the read. A promise is awaited, null stands for any failure. While the
/// page changes the expression may find no document to run in, then it runs in the next one. One that may have run
/// already never runs again, it can hold a click.
pub async fn iso_eval(page: &chromey::Page, expression: &str) -> Value {
    let started = Instant::now();
    loop {
        match iso_once(page, expression).await {
            Ok(value) => return value,
            Err(ran) if ran || started.elapsed() > CHANGING => return Value::Null,
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}

/// How long a read waits for the next document while the page changes.
const CHANGING: Duration = Duration::from_secs(5);

/// The error says whether the expression may have run.
async fn iso_once(page: &chromey::Page, expression: &str) -> std::result::Result<Value, bool> {
    let world = CreateIsolatedWorldParams::builder().frame_id(page.mainframe().await.ok().flatten().ok_or(false)?).world_name("w").grant_univeral_access(true);
    let world = page.execute(world.build().map_err(|_| true)?).await.map_err(|_| false)?.execution_context_id;
    let eval = EvaluateParams::builder().expression(expression).context_id(world).return_by_value(true).await_promise(true).build().map_err(|_| true)?;
    let answer = page.execute(eval).await.map_err(|e| !e.to_string().contains("Cannot find context"))?;
    Ok(answer.result.result.value.clone().unwrap_or(Value::Null))
}

/// The element an expression finds, as a handle for the DOM commands.
async fn iso_object(page: &chromey::Page, expression: &str) -> Option<RemoteObjectId> {
    let world = CreateIsolatedWorldParams::builder().frame_id(page.mainframe().await.ok()??).world_name("w").grant_univeral_access(true).build().ok()?;
    let world = page.execute(world).await.ok()?.execution_context_id;
    let eval = EvaluateParams::builder().expression(expression).context_id(world).build().ok()?;
    page.execute(eval).await.ok()?.result.result.object_id.clone()
}

/// A left click as a real mouse reports it: move, press with `buttons: 1`, release with `buttons: 0`.
pub async fn click(page: &chromey::Page, at: Point) {
    let ev = |t: DispatchMouseEventType, button: MouseButton, buttons: i64| {
        DispatchMouseEventParams::builder().r#type(t).x(at.x).y(at.y).button(button).buttons(buttons).click_count(1).modifiers(0).build()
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
                    click(page, Point::new(x, y)).await;
                    clicks += 1;
                    last_click = Some(Instant::now());
                }
        }
        tokio::time::sleep(Duration::from_millis(1000)).await;
    }
    if saw_challenge { Gate::Failed { clicks } } else { Gate::Open }
}
