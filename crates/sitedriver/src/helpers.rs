//! Pure helpers flows reach through `ctx`, with no effects. Ported from the werkright crawler so both agree.

use chrono::{DateTime, Utc};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<[^>]*>").unwrap());
static ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<li\b[^>]*>").unwrap());
static BLOCK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)</?(?:br|p|div|h[1-6]|tr|ul|ol|li|section|article|blockquote)\b[^>]*>").unwrap());
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\S\n]+").unwrap());
static BEFORE_PUNCT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" +([,.;:!?)])").unwrap());
static BLANK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n{3,}").unwrap());

pub fn decode(x: &str) -> String {
    x.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&nbsp;", " ")
}

/// Html (often entity encoded) to text that keeps paragraphs and lists, for rendering with pre-line.
pub fn html(input: &str) -> String {
    let once = decode(input);
    let items = ITEM.replace_all(&once, "\n• ");
    let blocks = BLOCK.replace_all(&items, "\n");
    let text = decode(&TAG.replace_all(&blocks, " "));
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let joined = SPACES.replace_all(&lines.join("\n"), " ").lines().map(str::trim).collect::<Vec<_>>().join("\n");
    let tidy = BEFORE_PUNCT.replace_all(&joined, "$1");
    BLANK.replace_all(&tidy, "\n\n").trim().to_string()
}

/// Rfc3339, rfc2822, epoch seconds or milliseconds, or a leading yyyy-mm-dd, to rfc3339 in UTC.
pub fn date(v: &Value) -> Option<String> {
    let parsed: Option<DateTime<Utc>> = match v {
        Value::Number(n) => {
            let x = n.as_i64()?;
            if x > 10_000_000_000 { DateTime::from_timestamp_millis(x) } else { DateTime::from_timestamp(x, 0) }
        }
        Value::String(x) => DateTime::parse_from_rfc3339(x)
            .or_else(|_| DateTime::parse_from_rfc2822(x))
            .map(|d| d.with_timezone(&Utc))
            .ok()
            .or_else(|| chrono::NaiveDate::parse_from_str(x.get(..10)?, "%Y-%m-%d").ok()?.and_hms_opt(0, 0, 0).map(|d| d.and_utc())),
        _ => None,
    };
    parsed.map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true))
}

/// Country name or code to ISO 3166 alpha 2.
pub fn iso(country: &str) -> Option<String> {
    let v = country.trim();
    if v.len() == 2 && v.chars().all(|c| c.is_ascii_alphabetic()) {
        return Some(v.to_uppercase());
    }
    let code = match v.to_lowercase().as_str() {
        "germany" | "deutschland" => "DE",
        "austria" | "österreich" => "AT",
        "switzerland" | "schweiz" | "suisse" => "CH",
        "liechtenstein" => "LI",
        "netherlands" | "the netherlands" => "NL",
        "belgium" => "BE",
        "luxembourg" => "LU",
        "france" => "FR",
        "italy" => "IT",
        "spain" => "ES",
        "portugal" => "PT",
        "ireland" => "IE",
        "united kingdom" | "uk" => "GB",
        "poland" => "PL",
        "czechia" | "czech republic" => "CZ",
        "sweden" => "SE",
        "denmark" => "DK",
        "norway" => "NO",
        "finland" => "FI",
        "united states" | "usa" | "united states of america" => "US",
        _ => return None,
    };
    Some(code.into())
}

pub fn workplace(remote: Option<bool>, hybrid: Option<bool>, onsite: Option<bool>) -> Option<String> {
    if hybrid == Some(true) {
        Some("hybrid".into())
    } else if remote == Some(true) {
        Some("remote".into())
    } else if onsite == Some(true) {
        Some("onsite".into())
    } else {
        None
    }
}

/// Min and max (numbers or numeric strings), currency and a period word to a werkright-core Pay shape.
pub fn pay(min: &Value, max: &Value, currency: &Value, period: &Value) -> Value {
    let num = |v: &Value| v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok())).filter(|x| *x > 0.0);
    let (lo, hi) = (num(min), num(max));
    if lo.is_none() && hi.is_none() {
        return Value::Null;
    }
    let p = period.as_str().unwrap_or_default().to_lowercase();
    let period = ["hour", "day", "week", "month", "year"].into_iter().find(|k| p.contains(k) || (*k == "year" && p.contains("annual")));
    let currency = currency.as_str().map(str::trim).filter(|c| !c.is_empty()).map(str::to_uppercase);
    json!({ "min": lo, "max": hi, "currency": currency, "period": period })
}

/// Elements of an html document or fragment matching a CSS selector, with their text, inner html and attributes.
pub fn select(html: &str, css: &str) -> Value {
    let Ok(selector) = scraper::Selector::parse(css) else { return json!({ "error": format!("bad selector {css}") }) };
    let doc = scraper::Html::parse_document(html);
    let found: Vec<Value> = doc
        .select(&selector)
        .map(|el| {
            let text = el.text().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
            let attrs: serde_json::Map<String, Value> = el.value().attrs().map(|(k, v)| (k.to_string(), json!(v))).collect();
            json!({ "text": text, "html": el.inner_html(), "attrs": attrs })
        })
        .collect();
    json!(found)
}
