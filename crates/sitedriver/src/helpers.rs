//! Pure helpers flows reach through `ctx`, with no effects.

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

static DOTTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d{1,2})[.-](\d{1,2})[.-](\d{4})\b").unwrap());

/// Rfc3339, rfc2822, epoch seconds or milliseconds, a leading yyyy-mm-dd or a German dd.mm.yyyy (or dd-mm-yyyy), to rfc3339 in UTC.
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
            .or_else(|| chrono::NaiveDate::parse_from_str(x.get(..10)?, "%Y-%m-%d").ok()?.and_hms_opt(0, 0, 0).map(|d| d.and_utc()))
            .or_else(|| {
                let c = DOTTED.captures(x.trim())?;
                chrono::NaiveDate::from_ymd_opt(c[3].parse().ok()?, c[2].parse().ok()?, c[1].parse().ok()?)?.and_hms_opt(0, 0, 0).map(|d| d.and_utc())
            }),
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
    // A place like "Munich, Bavaria, Germany" names its country last.
    if let Some((_, last)) = country.rsplit_once(',') {
        return iso(last).or_else(|| iso(country.replace(',', " ").trim()));
    }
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

/// Min and max (numbers or numeric strings), currency and a period word to `{ min, max, currency, period }`.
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

static MONTH_YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\d{1,2})[./](\d{4}|\d{2})\b").unwrap());
// "Februar/März 2027" names a start range, its first month is the start.
static NAMED_MONTH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b([a-zäöü]{3,9})\.?(?:\s*/\s*[a-zäöü]{3,9}\.?)?\s+(\d{4})\b").unwrap());
const MONTHS: &[&[&str]] = &[
    &["jan", "januar", "january", "jän", "jänner"],
    &["feb", "februar", "february"],
    &["mar", "mär", "märz", "maerz", "march"],
    &["apr", "april"],
    &["mai", "may"],
    &["jun", "juni", "june"],
    &["jul", "juli", "july"],
    &["aug", "august"],
    &["sep", "sept", "september"],
    &["okt", "oct", "oktober", "october"],
    &["nov", "november"],
    &["dez", "dec", "dezember", "december"],
];

/// A start like `01.03.2027`, `2027-03-01`, `03/2027`, `01/27`, `März 2027` or `Mar 2027` to `yyyy-mm`.
pub fn month(v: &Value) -> Option<String> {
    if let Some(d) = date(v) {
        return Some(d[..7].to_string());
    }
    let text = v.as_str()?;
    if let Some(c) = MONTH_YEAR.captures(text) {
        let m: u32 = c[1].parse().ok()?;
        let year = if c[2].len() == 2 { format!("20{}", &c[2]) } else { c[2].to_string() };
        return (1..=12).contains(&m).then(|| format!("{year}-{m:02}"));
    }
    let c = NAMED_MONTH.captures(text)?;
    let word = c[1].to_lowercase();
    let m = MONTHS.iter().position(|names| names.contains(&word.as_str()))? + 1;
    Some(format!("{}-{m:02}", &c[2]))
}

static SHARE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(\d{1,3})\s*%\s*(remote|home|vor ort|on.?site|präsenz)|(remote|vor ort|on.?site)\s*\(?\s*(\d{1,3})\s*%").unwrap());

/// A workplace from text a source writes: "60 % remote", "Remote (30 %)", "50% vor Ort", "Hybrid", "Fully remote",
/// "München/Remote". In a long text only a stated share counts.
pub fn workplace_text(text: &str) -> Option<String> {
    let t = text.to_lowercase();
    if let Some(c) = SHARE.captures(&t) {
        let (pct, kind) = match (c.get(1), c.get(2), c.get(3), c.get(4)) {
            (Some(p), Some(k), _, _) => (p.as_str(), k.as_str()),
            (_, _, Some(k), Some(p)) => (p.as_str(), k.as_str()),
            _ => return None,
        };
        let pct: u32 = pct.parse().ok()?;
        let remote = if kind == "remote" || kind == "home" { pct } else { 100u32.saturating_sub(pct) };
        return Some(match remote {
            0 => "onsite",
            100.. => "remote",
            _ => "hybrid",
        }
        .into());
    }
    // In a long text (a description) loose words mean nothing, only a stated share counts.
    if t.chars().count() > 120 {
        return None;
    }
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    let onsite_words = ["vor ort", "onsite", "on-site", "on site", "präsenz", "in office", "im büro"];
    // "München/Remote", "Berlin & Remote", "Remote oder vor Ort", "Remote, sporadisch Workshops in Stuttgart":
    // a place, on site or occasional visits next to remote is both.
    let joined = ["/", "&", "+", "|", "·", " oder ", " or ", " und ", " and "].iter().any(|j| t.contains(j));
    let visits = has(&["sporadisch", "gelegentlich", "teilweise", "occasional", "workshop", "termine"]);
    if has(&["remote"]) && (has(&onsite_words) || joined || visits) {
        return Some("hybrid".into());
    }
    if has(&["hybrid"]) {
        Some("hybrid".into())
    } else if has(&["remote", "home office", "homeoffice", "mobiles arbeiten"]) {
        Some("remote".into())
    } else if has(&onsite_words) {
        Some("onsite".into())
    } else {
        None
    }
}
