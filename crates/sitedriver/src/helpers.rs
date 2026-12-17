//! Pure helpers flows reach through `ctx`, with no effects.

use chrono::{DateTime, Utc};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

/// Html to text that keeps paragraphs and lists, for rendering with pre-line.
pub fn html(input: &str) -> String {
    let once = text(input);
    // Feeds that encode their markup (`&lt;p&gt;`, `&amp;#xa;`) leave tags or entities in the text, a second pass reads them.
    if ENCODED.is_match(&once) { text(&once) } else { once }
}

static ENCODED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"</?[a-zA-Z][^<>]*>|&(?:#\d+|#x[0-9a-fA-F]+|[a-zA-Z]+);").unwrap());

fn text(input: &str) -> String {
    let mut raw = String::new();
    text_of(scraper::Html::parse_fragment(input).root_element(), &mut raw);
    let mut out = String::new();
    let mut blank = false;
    for line in raw.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")) {
        if line.is_empty() {
            blank = !out.is_empty();
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank { "\n\n" } else { "\n" });
        }
        out.push_str(&BEFORE_PUNCT.replace_all(&line, "$1$2"));
        blank = false;
    }
    out
}

static BEFORE_PUNCT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" +([,.;:!?)])(\s|$)").unwrap());

const BLOCKS: &[&str] = &["p", "div", "h1", "h2", "h3", "h4", "h5", "h6", "tr", "ul", "ol", "li", "dl", "dt", "dd", "table", "section", "article", "header", "footer", "blockquote", "pre", "hr"];

fn text_of(el: scraper::ElementRef, out: &mut String) {
    for child in el.children() {
        match child.value() {
            // Feeds mix plain text into markup, its line breaks are kept.
            scraper::Node::Text(t) => out.extend(t.chars().map(|c| if c.is_whitespace() && c != '\n' { ' ' } else { c })),
            scraper::Node::Element(e) => {
                let name = e.name();
                if matches!(name, "script" | "style" | "template") {
                    continue;
                }
                if name == "br" {
                    out.push('\n');
                    continue;
                }
                if matches!(name, "td" | "th") {
                    out.push(' ');
                }
                let block = BLOCKS.contains(&name);
                if block {
                    out.push('\n');
                }
                if name == "li" {
                    out.push_str("• ");
                }
                if let Some(inner) = scraper::ElementRef::wrap(child) {
                    text_of(inner, out);
                }
                if block {
                    out.push('\n');
                }
            }
            _ => {}
        }
    }
}

/// Html to the Markdown subset a page renders as structure: `## ` headings, `- ` and `1. ` list items (two spaces
/// per nesting level, no blank line between items), `**bold**`, paragraphs split by one blank line. Plain text and
/// entity encoded markup are read like `html`. Links keep only their text.
pub fn markdown(input: &str) -> String {
    let once = text(input);
    let source = if ENCODED.is_match(&once) { once } else { input.to_string() };
    let mut w = Md::default();
    w.walk(scraper::Html::parse_fragment(&source).root_element());
    tidy_markdown(&w.out)
}

#[derive(Default)]
struct Md {
    out: String,
    /// One entry per open list, the next number for an ordered one.
    lists: Vec<Option<usize>>,
    /// Inside a list item, blocks are only spaces, so an item never splits into paragraphs.
    in_item: usize,
}

impl Md {
    fn paragraph(&mut self) {
        if self.in_item == 0 {
            self.out.push_str("\n\n");
        } else {
            self.out.push(' ');
        }
    }

    fn walk(&mut self, el: scraper::ElementRef) {
        for child in el.children() {
            match child.value() {
                scraper::Node::Text(t) => self.out.extend(t.chars().map(|c| if c.is_whitespace() && c != '\n' { ' ' } else { c })),
                scraper::Node::Element(e) => {
                    let Some(inner) = scraper::ElementRef::wrap(child) else { continue };
                    match e.name() {
                        "script" | "style" | "template" => {}
                        "br" => self.out.push('\n'),
                        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" if self.in_item == 0 => {
                            let heading = collapse(&inner.text().collect::<String>());
                            if !heading.is_empty() {
                                self.out.push_str(&format!("\n\n## {heading}\n\n"));
                            }
                        }
                        "strong" | "b" => {
                            let bold = collapse(&inner.text().collect::<String>());
                            if !bold.is_empty() {
                                self.out.push_str(&format!(" **{bold}** "));
                            }
                        }
                        name @ ("ul" | "ol") => {
                            self.out.push_str(if self.in_item == 0 { "\n\n" } else { "\n" });
                            self.lists.push((name == "ol").then_some(1));
                            let depth = self.in_item;
                            self.in_item = 0;
                            self.walk(inner);
                            self.in_item = depth;
                            self.lists.pop();
                            self.out.push_str(if self.in_item == 0 { "\n\n" } else { "\n" });
                        }
                        "li" => {
                            let indent = "  ".repeat(self.lists.len().saturating_sub(1));
                            let marker = match self.lists.last_mut() {
                                Some(Some(n)) => {
                                    *n += 1;
                                    format!("{}. ", *n - 1)
                                }
                                _ => "- ".to_string(),
                            };
                            self.out.push_str(&format!("\n{indent}\u{1}{marker}"));
                            self.in_item += 1;
                            self.walk(inner);
                            self.in_item -= 1;
                            self.out.push('\n');
                        }
                        "td" | "th" => {
                            self.out.push(' ');
                            self.walk(inner);
                        }
                        name if BLOCKS.contains(&name) => {
                            self.paragraph();
                            self.walk(inner);
                            self.paragraph();
                        }
                        _ => self.walk(inner),
                    }
                }
                _ => {}
            }
        }
    }
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whitespace collapsed per line, list indents kept (marked with \u{1} while walking), empty items and empty bold
/// dropped, at most one blank line in a row and none between list items.
fn tidy_markdown(raw: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for line in raw.lines() {
        let (indent, rest) = match line.find('\u{1}') {
            Some(i) if line[..i].trim().is_empty() => (line[..i].to_string(), &line[i + 1..]),
            _ => (String::new(), line),
        };
        let body = BEFORE_PUNCT.replace_all(&collapse(rest), "$1$2").replace("** **", " ").replace("****", "");
        let empty_item = EMPTY_ITEM.is_match(&body);
        if body.is_empty() || empty_item {
            if lines.last().is_some_and(|l| !l.is_empty()) {
                lines.push(String::new());
            }
            continue;
        }
        let item = !indent.is_empty() || LIST_MARKER.is_match(&body);
        // Items of one list follow each other directly.
        if item && lines.len() >= 2 && lines.last().is_some_and(String::is_empty) && LIST_MARKER.is_match(lines[lines.len() - 2].trim_start()) {
            lines.pop();
        }
        lines.push(format!("{indent}{body}"));
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

static LIST_MARKER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:- |\d+\. )").unwrap());
static EMPTY_ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:-|\d+\.)$").unwrap());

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

/// Lower case ISO names, unofficial names, codes and the names in the market languages, to ISO 3166 alpha 2.
static COUNTRIES: LazyLock<std::collections::HashMap<String, String>> = LazyLock::new(|| {
    let mut map = std::collections::HashMap::new();
    for c in keshvar::CountryIterator::new() {
        let code = c.alpha2().to_string().to_uppercase();
        let translated = ["en", "de", "nl", "fr", "it", "es", "pl"].into_iter().filter_map(|l| c.translations().get(l).copied());
        let alpha3 = c.alpha3().to_string();
        let names = [c.iso_short_name(), c.iso_long_name(), &code, &alpha3].into_iter().chain(c.unofficial_name_list().iter().copied()).chain(translated);
        for name in names {
            map.entry(name.to_lowercase()).or_insert_with(|| code.clone());
        }
    }
    for (alias, code) in [("oesterreich", "AT"), ("scotland", "GB"), ("korea", "KR"), ("uae", "AE"), ("emirates", "AE")] {
        map.insert(alias.to_string(), code.to_string());
    }
    map
});

/// Country name (English, German, Dutch), alpha 2 or alpha 3 code to ISO 3166 alpha 2.
pub fn iso(country: &str) -> Option<String> {
    // A place like "Munich, Bavaria, Germany" names its country last.
    if let Some((_, last)) = country.rsplit_once(',') {
        return iso(last).or_else(|| iso(country.replace(',', " ").trim()));
    }
    let name = country.trim().to_lowercase();
    // Abbreviations come dotted too: U.S., U.K., U.S.A.
    COUNTRIES.get(&name).or_else(|| COUNTRIES.get(&name.replace('.', ""))).cloned()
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

/// The JSON value a page script assigns after `marker` (`window.__STATE__=`), read up to where that value ends.
pub fn script_json(html: &str, marker: &str) -> Value {
    let Some((_, rest)) = html.split_once(marker) else { return Value::Null };
    let Some(start) = rest.find(['{', '[']) else { return Value::Null };
    serde_json::Deserializer::from_str(&rest[start..]).into_iter::<Value>().next().and_then(Result::ok).unwrap_or(Value::Null)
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
