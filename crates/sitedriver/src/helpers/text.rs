//! Html to text and to Markdown, and reading values out of a page: a script's JSON state, elements by selector.

use base64::prelude::{BASE64_STANDARD, BASE64_STANDARD_NO_PAD, Engine};
use regex::Regex;
use serde_json::{Value, json};
use std::collections::HashSet;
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

/// Html to Markdown (htmd, CommonMark): links become their text, the job page shows no outbound links from ad text.
/// Tables read as lines, a page without the table extension would show their pipes.
pub fn markdown(input: &str) -> String {
    let encoded = ENCODED.is_match(&text(input));
    let markup = if encoded { decode(input) } else { input.to_string() };
    // Feeds mix plain text into markup, a line break between two words is meant as one.
    let markup = BREAK.replace_all(&markup, |c: &regex::Captures| if c.get(1).is_some() { c[0].to_string() } else { "<br>".repeat(c[0].matches('\n').count()) });
    typed_markup(tidy(&MARKDOWN.convert(markup.as_ref()).unwrap_or_default()))
}

/// Takes out markup somebody typed as text into the editor: tags that are closed again and lines of nothing but CSS.
fn typed_markup(text: String) -> String {
    if !text.contains("</") && !text.contains('{') {
        return text;
    }
    let closed: HashSet<String> = TYPED_TAG.captures_iter(&text).filter(|c| !c[1].is_empty()).map(|c| c[2].to_lowercase()).collect();
    let bare = TYPED_TAG.replace_all(&text, |c: &regex::Captures| if closed.contains(&c[2].to_lowercase()) { String::new() } else { c[0].to_string() });
    let kept = bare.lines().filter(|line| !CSS_LINE.is_match(line)).collect::<Vec<_>>().join("\n");
    GAP.replace_all(&kept, "\n\n").trim().to_string()
}

static TYPED_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)<(/?)(h[1-6]|p|div|span|ul|ol|li|b|strong|i|em|u|font|table|tbody|tr|td|a)(?:\s+[a-z-]+=(?:"[^"]*"|'[^']*'))*\s*>"#).unwrap());
static CSS_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:[\w\s.,#:>*-]+\{(?:\s*[a-z-]+\s*:[^{};]+;?)+\s*\}\s*)+$").unwrap());
static GAP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n{3,}").unwrap());

/// A tag, a block's with the space around it, or else a line break in the text.
static BREAK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"(\s*</?(?i:{}|t[dh]|thead|tbody|br)\b[^>]*>\s*|<[^>]*>)|\s*\n\s*", BLOCKS.join("|"))).unwrap());

/// One level of entities read, the tags stay: a textarea holds text only.
fn decode(input: &str) -> String {
    scraper::Html::parse_fragment(&format!("<textarea>{input}</textarea>")).root_element().text().collect()
}

/// Every run of whitespace one space, no blank line between list items, no marks without text. htmd escapes whatever
/// could be markup somewhere, readers of the plain text would see those backslashes.
fn tidy(raw: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut blank = false;
    for line in raw.lines() {
        let body = line.split_whitespace().collect::<Vec<_>>().join(" ");
        let body = single_bold(&body);
        let body = ESCAPED.replace_all(&AFTER_MARK.replace_all(&body, "$1$2"), "$1").into_owned();
        if body.trim_matches(['#', '-', '*', ' ']).is_empty() {
            blank = true;
            continue;
        }
        if blank && out.last().is_some_and(|last| !(ITEM.is_match(last) && ITEM.is_match(&body))) {
            out.push(String::new());
        }
        // A single space comes from the source, a list item's text is indented by two or more.
        let indent = Some(line.len() - line.trim_start_matches(' ').len()).filter(|n| *n > 1).unwrap_or(0);
        out.push(format!("{:indent$}{body}", ""));
        blank = false;
    }
    out.join("\n")
}

/// Bold inside bold gets its marks twice, and between two bold parts next to each other stand the end of one and the start of
/// the next. Stars of the text itself are still escaped here.
fn single_bold(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut depth = 0;
    let mut rest = line;
    while let Some(at) = rest.find('*') {
        let run = rest[at..].bytes().take_while(|b| *b == b'*').count();
        let escaped = rest[..at].ends_with('\\');
        out.push_str(&rest[..at]);
        let (marks, now) = match (run, depth) {
            _ if escaped => (run, depth),
            (4, 1) => (0, 1),
            (4, 0) => (2, 2),
            (4, _) => (2, 0),
            (2, 2) => (0, 1),
            (2, _) => (2, 1 - depth),
            _ => (run, depth),
        };
        out.push_str(&rest[at..at + marks]);
        depth = now;
        rest = &rest[at + run..];
    }
    out + rest
}

static ESCAPED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\([[:punct:]])").unwrap());
/// A space inside the end of bold text comes out behind its marks.
static AFTER_MARK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\w[^\s*]?\*{1,3}) ([,.:;!?](?:\s|$))").unwrap());
static ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^ *(?:-|\d+\.) ").unwrap());

static MARKDOWN: LazyLock<htmd::HtmlToMarkdown> = LazyLock::new(|| {
    use htmd::element_handler::{Element, Handlers};
    use htmd::options::{BulletListMarker, Options};
    let inside = |h: &dyn Handlers, e: &Element| h.walk_children_content(e.node, e.context);
    htmd::HtmlToMarkdown::builder()
        .skip_tags(vec!["script", "style", "template", "img", "iframe", "svg"])
        .options(Options { bullet_list_marker: BulletListMarker::Dash, ul_bullet_spacing: 1, ol_number_spacing: 1, ..Default::default() })
        // htmd's own span drops the line breaks at its ends.
        .add_handler(vec!["a", "span", "thead", "tbody", "tfoot"], move |h: &dyn Handlers, e: &Element| Some(inside(h, e).into()))
        .add_handler(vec!["table", "tr"], move |h: &dyn Handlers, e: &Element| Some(format!("\n\n{}\n\n", inside(h, e)).into()))
        .add_handler(vec!["td", "th"], move |h: &dyn Handlers, e: &Element| Some(format!("{} ", inside(h, e)).into()))
        // Text of a list outside its items starts a new line.
        .add_handler(vec!["li"], |h: &dyn Handlers, e: &Element| h.fallback(e).map(|r| format!("{}\n", r.content).into()))
        .build()
});

/// The JSON value a page script assigns after `marker` (`window.__STATE__=`), read up to where that value ends.
pub fn script_json(html: &str, marker: &str) -> Value {
    let Some((_, rest)) = html.split_once(marker) else { return Value::Null };
    let Some(start) = rest.find(['{', '[']) else { return Value::Null };
    serde_json::Deserializer::from_str(&rest[start..]).into_iter::<Value>().next().and_then(Result::ok).unwrap_or(Value::Null)
}

/// Elements of an html document or fragment matching a CSS selector, with their text, inner html and attributes.
pub fn select(html: &str, css: &str) -> Result<Vec<Value>, String> {
    let selector = scraper::Selector::parse(css).map_err(|_| format!("bad selector {css}"))?;
    let doc = scraper::Html::parse_document(html);
    Ok(doc
        .select(&selector)
        .map(|el| {
            let text = el.text().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
            let attrs: serde_json::Map<String, Value> = el.value().attrs().map(|(k, v)| (k.to_string(), json!(v))).collect();
            json!({ "text": text, "raw": el.text().collect::<String>(), "html": el.inner_html(), "attrs": attrs })
        })
        .collect())
}

/// The global `btoa`: one byte per character, anything above U+00FF is an error as in a browser.
pub fn btoa(s: &str) -> Result<String, String> {
    let bytes = s.chars().map(|c| u8::try_from(u32::from(c))).collect::<Result<Vec<_>, _>>().map_err(|_| "btoa takes characters up to U+00FF")?;
    Ok(BASE64_STANDARD.encode(bytes))
}

/// The global `atob`: one character per byte, whitespace and missing padding are fine as in a browser.
pub fn atob(s: &str) -> Result<String, String> {
    let kept: String = s.split_ascii_whitespace().collect();
    let bytes = BASE64_STANDARD_NO_PAD.decode(kept.trim_end_matches('=')).map_err(|e| format!("atob: {e}"))?;
    Ok(bytes.into_iter().map(char::from).collect())
}
