use crate::iso_eval;
use serde::{Deserialize, Serialize};

/// Walls we recognize but do not solve.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Wall {
    AwsWaf,
    DataDome,
    PerimeterX,
    Imperva,
    Recaptcha,
    Hcaptcha,
    /// Cloudflare, CloudFront or Akamai turn this browser away, there is nothing to pass.
    Blocked,
}

pub struct State {
    /// `document.readyState` is complete. Fragments and API answers have no title, so this decides "loaded".
    pub ready: bool,
    /// An interstitial is in front of the page (Cloudflare challenge or Akamai proof of work).
    pub challenge: bool,
    /// Where to click the Turnstile checkbox, when it is shown and not solved yet.
    pub checkbox: Option<(f64, f64)>,
    pub wall: Option<Wall>,
    /// Chrome's own error page (the body carries the `neterror` class), with its `ERR_` code.
    pub net_error: Option<String>,
}

/// Runs in the isolated world, so it only sees the DOM. The Turnstile iframe sits in a closed shadow root,
/// its host is the element before the hidden response input, and the 300 px iframe is centered in a host that
/// can be wider. Only challenge pages carry the inline `_cf_chl_opt` setup, ordinary pages behind Cloudflare
/// load the challenge platform script too, so that script alone means nothing.
const PROBE: &str = r##"(() => {
  // The whole page: a challenge page can be over 300 KB with its setup script near the end.
  const head = document.documentElement ? document.documentElement.innerHTML : "";
  const q = (s) => document.querySelector(s);
  // A page with a captcha in its form keeps the frame of the challenge ready, hidden or far outside the window.
  const seen = (s) => [...document.querySelectorAll(s)].some((e) => {
    const r = e.getBoundingClientRect();
    return r.width > 10 && r.height > 10 && r.bottom > 0 && r.right > 0 && getComputedStyle(e).visibility !== "hidden";
  });
  let checkbox = null;
  const input = q('input[name="cf-turnstile-response"], input[id^="cf-chl-widget"]');
  if (input && !(input.value || "").length) {
    const host = input.previousElementSibling || input.parentElement;
    const r = host ? host.getBoundingClientRect() : null;
    if (r && r.width > 10 && r.height > 10) {
      checkbox = [r.x + Math.max(0, (r.width - 300) / 2) + 28, r.y + r.height / 2];
    }
  }
  const cloudflare = head.includes("_cf_chl_opt") || !!q("#challenge-form, #challenge-stage, #cf-challenge-running");
  // Akamai Bot Manager's interstitial runs a proof of work and reloads into the page by itself.
  const akamai = !!q("#sec-if-cpt-container, #sec-cpt-if, .sec-container #sec-text-if");
  // Vendor scripts also run on normal pages, so a wall only counts when the page is actually held back:
  // the vendor's own captcha element, or next to no text besides the vendor markers.
  const text = document.body ? (document.body.innerText || "").trim() : "";
  const held = text.length < 1500;
  let wall = null;
  if (q("#captcha-container, awswaf-captcha") || (held && /awswaf|AwsWafIntegration/i.test(head))) wall = "aws_waf";
  else if (held && /captcha-delivery\.com/.test(head)) wall = "data_dome";
  else if (q("#px-captcha") || (held && /px-captcha/i.test(head))) wall = "perimeter_x";
  else if (held && /_Incapsula_Resource/i.test(head)) wall = "imperva";
  else if (!cloudflare && held && seen('iframe[src*="recaptcha/api2/bframe"], iframe[src*="recaptcha/enterprise/bframe"]')) wall = "recaptcha";
  else if (!cloudflare && held && seen('iframe[src*="hcaptcha.com"][src*="challenge"]')) wall = "hcaptcha";
  else if (held && (q('[data-translate="block_headline"]') || /\b403 ERROR\b[\s\S]*request (blocked|could not be satisfied)/i.test(text) || /^Access Denied[\s\S]*errors\.edgesuite\.net/i.test(text))) wall = "blocked";
  const netError = document.body && document.body.classList.contains("neterror")
    ? ((text.match(/ERR_[A-Z0-9_]+/) || [])[0] || "ERR_UNKNOWN") : null;
  return { ready: document.readyState === "complete", challenge: cloudflare || akamai, checkbox, wall, netError };
})()"##;

pub async fn read(page: &chromey::Page) -> State {
    let v = iso_eval(page, PROBE).await;
    let checkbox = v["checkbox"].as_array().and_then(|a| Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?)));
    State {
        ready: v["ready"].as_bool().unwrap_or(false),
        challenge: v["challenge"].as_bool().unwrap_or(false),
        checkbox,
        wall: serde_json::from_value(v["wall"].clone()).ok(),
        net_error: v["netError"].as_str().map(String::from),
    }
}
