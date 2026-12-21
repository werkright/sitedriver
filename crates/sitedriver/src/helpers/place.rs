//! Countries to ISO 3166 codes and the workplace (remote, hybrid, on site) from flags or text.

use regex::Regex;
use std::sync::LazyLock;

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
