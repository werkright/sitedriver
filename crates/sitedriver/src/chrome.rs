//! The server side `Browser`: Chrome launched (or connected over CDP) by sitedriver-browser on the first browser
//! call. Each `Chrome` value owns one tab, so concurrent runs each create their own and close it afterwards.

use crate::runtime::{Browser, LocalFuture};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

pub use sitedriver_browser::Config;

/// Chrome keeps memory of every page a tab showed, so a long run moves to a fresh tab this often. Cookies live in
/// the profile, a signed in session carries over.
const PAGES_PER_TAB: u32 = 50;

#[derive(Default)]
pub struct Chrome {
    /// None reads the `SITEDRIVER_*` variables on the first browser call.
    config: Option<Config>,
    tab: RefCell<Option<Rc<(sitedriver_browser::Browser, sitedriver_browser::Tab)>>>,
    pages: Cell<u32>,
}

impl Chrome {
    /// A Chrome with settings the embedding app chose, for example a profile of its own on the person's screen.
    pub fn new(config: Config) -> Self {
        Self { config: Some(config), ..Self::default() }
    }

    async fn tab(&self) -> Result<Rc<(sitedriver_browser::Browser, sitedriver_browser::Tab)>, String> {
        if let Some(t) = self.tab.borrow().clone() {
            return Ok(t);
        }
        let cfg = match &self.config {
            Some(c) => c.clone(),
            None => Config::from_env().map_err(|e| format!("{e:#}"))?,
        };
        let browser = sitedriver_browser::Browser::launch(&cfg).await.map_err(|e| format!("launch: {e:#}"))?;
        let tab = browser.tab().await.map_err(|e| format!("tab: {e:#}"))?;
        let t = Rc::new((browser, tab));
        *self.tab.borrow_mut() = Some(t.clone());
        Ok(t)
    }

    async fn fresh_tab(&self) -> Result<(), String> {
        let Some(old) = self.tab.borrow_mut().take() else { return Ok(()) };
        let (browser, tab) = match Rc::try_unwrap(old) {
            Ok(pair) => pair,
            Err(shared) => {
                *self.tab.borrow_mut() = Some(shared);
                return Ok(());
            }
        };
        let next = browser.tab().await.map_err(|e| format!("tab: {e:#}"))?;
        tab.close().await;
        *self.tab.borrow_mut() = Some(Rc::new((browser, next)));
        Ok(())
    }
}

impl Browser for Chrome {
    fn goto<'a>(&'a self, url: &'a str, timeout: Duration) -> LocalFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            self.pages.set(self.pages.get() + 1);
            if self.pages.get() % PAGES_PER_TAB == 0 {
                self.fresh_tab().await?;
            }
            let t = self.tab().await?;
            let visit = t.1.goto(url, timeout).await.map_err(|e| format!("{e:#}"))?;
            Ok(json!(visit))
        })
    }

    fn fetch<'a>(&'a self, method: &'a str, url: &'a str, headers: &'a Value, body: Option<&'a str>) -> LocalFuture<'a, Result<Value, String>> {
        Box::pin(async move { Ok(self.tab().await?.1.fetch(method, url, headers, body).await) })
    }

    fn act<'a>(&'a self, action: &'a Value) -> LocalFuture<'a, Result<Value, String>> {
        Box::pin(async move { self.tab().await?.1.act(action).await })
    }

    fn close(&self) -> LocalFuture<'_, ()> {
        Box::pin(async move {
            let taken = self.tab.borrow_mut().take();
            if let Some(t) = taken
                && let Ok((browser, tab)) = Rc::try_unwrap(t)
            {
                tab.close().await;
                browser.close().await;
            }
        })
    }
}
