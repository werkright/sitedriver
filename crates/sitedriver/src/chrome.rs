//! The server side `Browser`: Chrome launched (or connected over CDP) by sitedriver-browser on the first browser
//! call. Each `Chrome` value owns one tab, so concurrent runs each create their own and close it afterwards.

use crate::runtime::{Browser, LocalFuture};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

#[derive(Default)]
pub struct Chrome {
    tab: RefCell<Option<Rc<(sitedriver_browser::Browser, sitedriver_browser::Tab)>>>,
}

impl Chrome {
    async fn tab(&self) -> Result<Rc<(sitedriver_browser::Browser, sitedriver_browser::Tab)>, String> {
        if let Some(t) = self.tab.borrow().clone() {
            return Ok(t);
        }
        let cfg = sitedriver_browser::Config::from_env().map_err(|e| format!("{e:#}"))?;
        let browser = sitedriver_browser::Browser::launch(&cfg).await.map_err(|e| format!("launch: {e:#}"))?;
        let tab = browser.tab().await.map_err(|e| format!("tab: {e:#}"))?;
        let t = Rc::new((browser, tab));
        *self.tab.borrow_mut() = Some(t.clone());
        Ok(t)
    }
}

impl Browser for Chrome {
    fn goto<'a>(&'a self, url: &'a str, timeout: Duration) -> LocalFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            let t = self.tab().await?;
            let visit = t.1.goto(url, timeout).await.map_err(|e| format!("{e:#}"))?;
            Ok(json!(visit))
        })
    }

    fn fetch<'a>(&'a self, method: &'a str, url: &'a str, headers: &'a Value, body: Option<&'a str>) -> LocalFuture<'a, Result<Value, String>> {
        Box::pin(async move { Ok(self.tab().await?.1.fetch(method, url, headers, body).await) })
    }

    fn close(&self) -> LocalFuture<'_, ()> {
        Box::pin(async move {
            let taken = self.tab.borrow_mut().take();
            if let Some(t) = taken
                && let Ok((browser, tab)) = Rc::try_unwrap(t)
            {
                tab.close().await;
                // A launched Chrome ends with its process anyway, a shared one over CDP must keep running.
                browser.disconnect();
            }
        })
    }
}
