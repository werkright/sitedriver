//! XML to a JSON tree, so flows read feeds like JSON. An element becomes its text when it has only text,
//! trimmed only as a whole, otherwise an object of child elements (a repeated name becomes an array, use `ctx.list` to normalize),
//! attributes as `@name` and mixed text as `#text`. CDATA counts as text.

use quick_xml::Reader;
use quick_xml::events::Event;
use serde_json::{Map, Value};

pub fn to_json(xml: &str) -> anyhow::Result<Value> {
    let mut reader = Reader::from_str(xml);
    let mut stack: Vec<(String, Map<String, Value>, String)> = vec![(String::new(), Map::new(), String::new())];
    loop {
        match reader.read_event()? {
            Event::Start(e) => {
                let mut attrs = Map::new();
                for a in e.attributes().flatten() {
                    attrs.insert(format!("@{}", a.key.as_ref()), Value::String(a.normalized_value(quick_xml::XmlVersion::Implicit1_0)?.into_owned()));
                }
                stack.push((e.name().as_ref().to_string(), attrs, String::new()));
            }
            Event::Empty(e) => {
                let mut attrs = Map::new();
                for a in e.attributes().flatten() {
                    attrs.insert(format!("@{}", a.key.as_ref()), Value::String(a.normalized_value(quick_xml::XmlVersion::Implicit1_0)?.into_owned()));
                }
                let name = e.name().as_ref().to_string();
                let value = if attrs.is_empty() { Value::String(String::new()) } else { Value::Object(attrs) };
                if let Some(parent) = stack.last_mut() {
                    insert(&mut parent.1, name, value);
                }
            }
            Event::Text(t) => {
                if let Some(top) = stack.last_mut() {
                    top.2.push_str(&t.xml10_content());
                }
            }
            Event::GeneralRef(r) => {
                if let Some(top) = stack.last_mut() {
                    let name: &str = r.as_ref();
                    match (r.resolve_char_ref()?, quick_xml::escape::resolve_html5_entity(name)) {
                        (Some(c), _) => top.2.push(c),
                        (None, Some(text)) => top.2.push_str(text),
                        (None, None) => top.2.push_str(&format!("&{name};")),
                    }
                }
            }
            Event::CData(c) => {
                if let Some(top) = stack.last_mut() {
                    top.2.push_str(c.as_ref());
                }
            }
            Event::End(_) => {
                let Some((name, children, text)) = stack.pop() else { break };
                let value = if children.is_empty() {
                    Value::String(text.trim().to_string())
                } else {
                    let mut children = children;
                    if !text.trim().is_empty() {
                        children.insert("#text".into(), Value::String(text.trim().to_string()));
                    }
                    Value::Object(children)
                };
                if let Some(parent) = stack.last_mut() {
                    insert(&mut parent.1, name, value);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(stack.pop().map(|(_, root, _)| Value::Object(root)).unwrap_or(Value::Null))
}

fn insert(map: &mut Map<String, Value>, name: String, value: Value) {
    match map.get_mut(&name) {
        Some(Value::Array(items)) => items.push(value),
        Some(existing) => {
            let first = existing.take();
            *existing = Value::Array(vec![first, value]);
        }
        None => {
            map.insert(name, value);
        }
    }
}
