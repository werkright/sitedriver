//! XML to a JSON tree, so flows read feeds like JSON. An element becomes its text when it has only text,
//! trimmed only as a whole, otherwise an object of child elements (a repeated name becomes an array, use `ctx.list` to normalize),
//! attributes as `@name` and mixed text as `#text`. CDATA counts as text.

use quick_xml::Reader;
use quick_xml::events::Event;
use serde_json::{Map, Value};

pub fn to_json(xml: &str) -> anyhow::Result<Value> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    let mut stack: Vec<(String, Map<String, Value>, String)> = vec![(String::new(), Map::new(), String::new())];
    loop {
        // The root entry stays on the stack to the end.
        let Some((_, children, text)) = stack.last_mut() else { break };
        match reader.read_event()? {
            Event::Start(e) => {
                let mut attrs = Map::new();
                for a in e.attributes().flatten() {
                    attrs.insert(format!("@{}", a.key.as_ref()), Value::String(a.normalized_value(quick_xml::XmlVersion::Implicit1_0)?.into_owned()));
                }
                stack.push((e.name().as_ref().to_string(), attrs, String::new()));
            }
            Event::Text(t) => text.push_str(&t.xml10_content()),
            Event::CData(c) => text.push_str(c.as_ref()),
            Event::GeneralRef(r) => match (r.resolve_char_ref()?, quick_xml::escape::resolve_html5_entity(r.as_ref())) {
                (Some(c), _) => text.push(c),
                (None, Some(known)) => text.push_str(known),
                (None, None) => text.push_str(&format!("&{};", AsRef::<str>::as_ref(&r))),
            },
            Event::End(_) => {
                let (text, mut value) = (text.trim().to_string(), std::mem::take(children));
                let Some((name, ..)) = stack.pop() else { break };
                let value = if value.is_empty() {
                    Value::String(text)
                } else {
                    if !text.is_empty() {
                        value.insert("#text".into(), Value::String(text));
                    }
                    Value::Object(value)
                };
                if let Some((_, parent, _)) = stack.last_mut() {
                    insert(parent, name, value);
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
