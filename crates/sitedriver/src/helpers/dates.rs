//! Dates and start months as sources write them, to rfc3339 and yyyy-mm.

use chrono::{DateTime, Utc};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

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
