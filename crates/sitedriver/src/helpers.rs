//! Pure helpers flows reach through `ctx`, with no effects. Ported from the werkright crawler so both agree.

use chrono::{DateTime, Utc};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<[^>]*>").unwrap());
static ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<li\b[^>]*>").unwrap());
static BLOCK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)</?(?:br|p|div|h[1-6]|tr|ul|ol|li|section|article|blockquote)\b[^>]*>").unwrap());
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\S\n]+").unwrap());
static BEFORE_PUNCT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" +([,.;:!?)])(\s|$)").unwrap());
static BLANK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n{3,}").unwrap());

pub fn decode(x: &str) -> String {
    html_escape::decode_html_entities(x).into_owned()
}

/// Html (often entity encoded) to text that keeps paragraphs and lists, for rendering with pre-line.
pub fn html(input: &str) -> String {
    let once = decode(input);
    let items = ITEM.replace_all(&once, "\n• ");
    let blocks = BLOCK.replace_all(&items, "\n");
    let text = decode(&TAG.replace_all(&blocks, " "));
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let joined = SPACES.replace_all(&lines.join("\n"), " ").lines().map(str::trim).collect::<Vec<_>>().join("\n");
    let tidy = BEFORE_PUNCT.replace_all(&joined, "$1$2");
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

static COUNTRIES: LazyLock<std::collections::HashMap<String, &'static str>> = LazyLock::new(|| {
    let mut map = std::collections::HashMap::new();
    for c in rust_iso3166::ALL {
        map.insert(c.name.to_lowercase(), c.alpha2);
        map.insert(c.alpha3.to_lowercase(), c.alpha2);
        if let Some((short, _)) = c.name.split_once(" (") {
            map.entry(short.to_lowercase()).or_insert(c.alpha2);
        }
    }
    for (alias, code) in ALIASES {
        map.insert((*alias).to_string(), *code);
    }
    map
});

/// Common English short forms and the German and Dutch names job boards use.
const ALIASES: &[(&str, &str)] = &[
    ("deutschland", "DE"), ("österreich", "AT"), ("oesterreich", "AT"), ("schweiz", "CH"), ("suisse", "CH"), ("svizzera", "CH"),
    ("niederlande", "NL"), ("nederland", "NL"), ("the netherlands", "NL"), ("holland", "NL"), ("belgien", "BE"), ("belgië", "BE"),
    ("luxemburg", "LU"), ("frankreich", "FR"), ("italien", "IT"), ("spanien", "ES"), ("polen", "PL"), ("tschechien", "CZ"),
    ("czech republic", "CZ"), ("dänemark", "DK"), ("schweden", "SE"), ("norwegen", "NO"), ("finnland", "FI"), ("irland", "IE"),
    ("großbritannien", "GB"), ("vereinigtes königreich", "GB"), ("united kingdom", "GB"), ("uk", "GB"), ("great britain", "GB"),
    ("england", "GB"), ("scotland", "GB"), ("usa", "US"), ("us", "US"), ("united states", "US"), ("vereinigte staaten", "US"),
    ("russia", "RU"), ("south korea", "KR"), ("korea", "KR"), ("vietnam", "VN"), ("turkey", "TR"), ("türkei", "TR"),
    ("iran", "IR"), ("taiwan", "TW"), ("bolivia", "BO"), ("venezuela", "VE"), ("tanzania", "TZ"), ("moldova", "MD"),
    ("ungarn", "HU"), ("rumänien", "RO"), ("griechenland", "GR"), ("kroatien", "HR"), ("slowakei", "SK"), ("slowenien", "SI"),
    ("uae", "AE"), ("emirates", "AE"), ("indien", "IN"), ("china", "CN"), ("japan", "JP"), ("kanada", "CA"), ("australien", "AU"),
];

/// Country name (English, German, Dutch), alpha 2 or alpha 3 code to ISO 3166 alpha 2.
pub fn iso(country: &str) -> Option<String> {
    let v = country.trim().to_lowercase();
    if let Some(code) = COUNTRIES.get(&v) {
        return Some((*code).to_string());
    }
    let upper = v.to_uppercase();
    rust_iso3166::from_alpha2(&upper).map(|_| upper)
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
    let period = period.as_str().and_then(period_word);
    let currency = currency.as_str().and_then(currency_code);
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
            json!({ "text": text, "raw": el.text().collect::<String>(), "html": el.inner_html(), "attrs": attrs })
        })
        .collect();
    json!(found)
}

/// Currency symbol, name or code to ISO 4217.
pub fn currency_code(raw: &str) -> Option<String> {
    let v = raw.trim();
    let code = match v.to_lowercase().as_str() {
        "" => return None,
        "€" | "euro" | "euros" => "EUR",
        "$" | "us$" | "usd$" | "dollar" | "us dollar" => "USD",
        "£" | "pound" | "pounds" | "gbp£" => "GBP",
        "¥" | "yen" | "jp¥" => "JPY",
        "₹" | "rupee" | "rupees" => "INR",
        "c$" | "ca$" => "CAD",
        "a$" | "au$" => "AUD",
        "nz$" => "NZD",
        "s$" => "SGD",
        "hk$" => "HKD",
        "r$" => "BRL",
        "chf" | "fr." | "sfr" | "swiss franc" | "swiss francs" | "franken" => "CHF",
        "zł" | "zloty" => "PLN",
        "kr" | "sek" => "SEK",
        other if other.len() == 3 && other.chars().all(|c| c.is_ascii_alphabetic()) => return Some(other.to_uppercase()),
        _ => return None,
    };
    Some(code.into())
}

const EMPLOYMENT: &[(&str, &[&str])] = &[
    ("permanent", &["permanent", "festanstellung", "festangestellt", "unbefristet", "direct_hire", "direct hire", "perm", "employment", "pv", "vast dienstverband", "vaste baan", "cdi", "indefinido", "contrato indefinido", "正社員"]),
    ("temporary", &["temporary", "temp", "befristet", "zeitarbeit", "arbeitnehmerüberlassung", "anü", "aü", "temporary_employment", "interim", "seasonal", "fixed_term", "fixed-term", "cdd", "intérim", "uitzend", "temporal", "派遣", "契約社員"]),
    ("contract", &["contract", "contractor", "contracting", "projekt", "project", "b2b", "detachering", "opdracht", "mission", "freelance contract", "consulting"]),
    ("freelance", &["freelance", "freelancer", "freiberuflich", "freiberufler", "selbstständig", "self-employed", "zzp", "indépendant", "autónomo", "業務委託", "mission freelance"]),
    ("internship", &["internship", "intern", "praktikum", "stage", "stagiaire", "prácticas", "インターン"]),
    ("apprenticeship", &["apprenticeship", "ausbildung", "trainee"]),
    ("working_student", &["working_student", "working student", "werkstudent", "werkstudentin"]),
    ("full_time", &["full_time", "full-time", "full time", "fulltime", "vollzeit", "ft", "voltijd", "temps plein", "jornada completa"]),
    ("part_time", &["part_time", "part-time", "part time", "parttime", "teilzeit", "pt", "deeltijd", "temps partiel", "media jornada"]),
];

/// Maps each comma separated employment type to the fixed werkright set. Unknown parts come back in the error list.
pub fn employment(raw: &str) -> (String, Vec<String>) {
    let mut out: Vec<&str> = Vec::new();
    let mut unknown = Vec::new();
    // Recruitee style codes join hours and contract, like fulltime_fixed_term.
    let raw = raw.to_lowercase().replace("fulltime_", "fulltime,").replace("parttime_", "parttime,");
    for part in raw.split([',', '/', ';']).map(|p| p.trim().to_lowercase()).filter(|p| !p.is_empty()) {
        match EMPLOYMENT.iter().find(|(_, words)| words.contains(&part.as_str())) {
            Some((name, _)) if !out.contains(name) => out.push(name),
            Some(_) => {}
            None => unknown.push(part),
        }
    }
    (out.join(", "), unknown)
}

const PERIODS: &[(&str, &[&str])] = &[
    ("hour", &["hour", "hr", "stunde", "std", "uur", "heure"]),
    ("day", &["day", "daily", "tag", "pt", "dag", "jour"]),
    ("week", &["week", "woche", "semaine"]),
    ("month", &["month", "monat", "maand", "mois"]),
    ("year", &["year", "annual", "annum", "yearly", "jahr", "p.a", "jaar", "an"]),
];

/// Pay period word in English, German, Dutch or French to hour, day, week, month or year.
pub fn period_word(raw: &str) -> Option<&'static str> {
    let p = raw.trim().to_lowercase();
    let words: Vec<&str> = p.split(|c: char| !c.is_alphanumeric() && c != '.').filter(|w| !w.is_empty()).collect();
    PERIODS.iter().find(|(_, keys)| keys.iter().any(|k| words.iter().any(|w| w.trim_end_matches('.') == k.trim_end_matches('.') || (k.len() > 3 && w.starts_with(k))))).map(|(name, _)| *name)
}
