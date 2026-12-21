//! Html to text and to Markdown, and reading values out of a page: a script's JSON state, elements by selector.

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

/// Html to Markdown (htmd, CommonMark): links become their text, the job page shows no outbound links from ad text.
pub fn markdown(input: &str) -> String {
    let once = text(input);
    let source = if ENCODED.is_match(&once) { once } else { input.to_string() };
    MARKDOWN.convert(&source).unwrap_or_default().trim().to_string()
}

static MARKDOWN: LazyLock<htmd::HtmlToMarkdown> = LazyLock::new(|| {
    use htmd::options::{BulletListMarker, HeadingStyle, Options};
    htmd::HtmlToMarkdown::builder()
        .skip_tags(vec!["script", "style", "template", "img", "iframe", "svg"])
        .options(Options { heading_style: HeadingStyle::Atx, bullet_list_marker: BulletListMarker::Dash, ul_bullet_spacing: 1, ol_number_spacing: 1, ..Default::default() })
        .add_handler(vec!["a"], |h: &dyn htmd::element_handler::Handlers, e: &htmd::element_handler::Element| {
            Some(h.walk_children_content(e.node, e.context).into())
        })
        .build()
});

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
