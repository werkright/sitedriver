//! Pay as sources state it, as fields or as text, to `{ min, max, currency, period }`.

use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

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
        "kč" => "CZK",
        "ft" => "HUF",
        "kr" | "sek" => "SEK",
        other => return keshvar::CurrencyCode::try_from(other).ok().map(|c| c.to_string()),
    };
    Some(code.into())
}

const PERIODS: &[(&str, &[&str])] = &[
    ("hour", &["hour", "hr", "h", "stunde", "stündlich", "std", "uur", "heure"]),
    ("day", &["day", "daily", "tag", "pt", "dag", "jour"]),
    ("week", &["week", "woche", "semaine"]),
    ("month", &["month", "monat", "maand", "mois"]),
    ("year", &["year", "annual", "annum", "yearly", "jahr", "jährlich", "p.a", "jaar", "an"]),
];

static AMOUNT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d+(?:[.,']\d{3})*)(?:[.,](\d{1,2}))?(?:\s*(k)\b)?(\s*%)?").unwrap());
static MONEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(us\$|c\$|a\$|chf|eur|usd|gbp|€|\$|£|₹)").unwrap());
static CAP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\W*(bis zu|bis|max\.?|maximal|up to|to)\b").unwrap());
static FLOOR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\W*(ab|from|min\.?|mindestens|starting at)\b").unwrap());

/// Pay as a source writes it, to `{ min, max, currency, period }`: "65,00 EUR/h", "80 - 95 €/Stunde", "bis 4.500 EUR
/// brutto monatlich", "$120k – $150k", "EUR 60.000 - EUR 70.000 per annum", "ab 600 € pro Tag". `period` is used
/// when the text names none. Without a currency it is not read as pay (a pay grade, a share like 80-100 %).
pub fn pay_text(text: &str, period: Option<&str>) -> Value {
    let Some(currency) = MONEY.find(text).and_then(|m| currency_code(m.as_str())) else { return Value::Null };
    let mut amounts: Vec<(f64, bool)> = AMOUNT
        .captures_iter(text)
        .filter(|c| c.get(4).is_none())
        .filter_map(|c| {
            let whole: f64 = c[1].replace(['.', ',', '\''], "").parse().ok()?;
            let cents = c.get(2).map_or(0.0, |d| format!("0.{}", d.as_str()).parse().unwrap_or(0.0));
            let k = c.get(3).is_some();
            Some(((whole + cents) * if k { 1000.0 } else { 1.0 }, k))
        })
        .take(2)
        .collect();
    // "90-110k": the k of the upper bound counts for the lower one too.
    if let [(lo, false), (hi, true)] = amounts.as_mut_slice()
        && *lo * 1000.0 <= *hi * 1.5
    {
        *lo *= 1000.0;
    }
    let amounts: Vec<f64> = amounts.into_iter().map(|(a, _)| a).collect();
    let (min, max) = match amounts.as_slice() {
        [] => return Value::Null,
        [one] if CAP.is_match(text) => (None, Some(*one)),
        [one] if FLOOR.is_match(text) => (Some(*one), None),
        [one] => (Some(*one), Some(*one)),
        [lo, hi, ..] => (Some(*lo), Some(*hi)),
    };
    let period = period_word(text).or_else(|| period.and_then(period_word));
    json!({ "min": min, "max": max, "currency": currency, "period": period })
}

/// Pay period word in English, German, Dutch or French to hour, day, week, month or year.
pub fn period_word(raw: &str) -> Option<&'static str> {
    let p = raw.trim().to_lowercase();
    let words: Vec<&str> = p.split(|c: char| !c.is_alphanumeric() && c != '.').filter(|w| !w.is_empty()).collect();
    PERIODS.iter().find(|(_, keys)| keys.iter().any(|k| words.iter().any(|w| w.trim_end_matches('.') == k.trim_end_matches('.') || (k.len() > 3 && w.starts_with(k))))).map(|(name, _)| *name)
}
