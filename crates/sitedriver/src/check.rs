//! Rules the schema cannot express. A manifest that passes promises flows that exist and are safe to run.

use crate::spec::{Auth, FORMAT, Manifest};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub path: String,
    pub message: String,
    /// Warnings are reported but do not fail a check.
    pub warning: bool,
}

/// `dir` is the site folder, used to read the flow files. Without it file checks are skipped.
pub fn check(m: &Manifest, dir: Option<&Path>) -> Vec<Problem> {
    let mut out = Vec::new();
    if m.spec != FORMAT {
        out.push(error("spec", format!("is {:?}, this engine reads {FORMAT}", m.spec)));
    }
    if !is_month(&m.sdk) {
        out.push(error("sdk", format!("{:?} is not a dated API like 2026-12", m.sdk)));
    }
    if m.flows.is_empty() {
        out.push(Problem { path: "flows".into(), message: "declares no flow yet, notes only".into(), warning: true });
    }
    if let Some(src) = &m.source
        && src.mode == crate::spec::Mode::Delta
        && src.expire_days.is_none()
    {
        out.push(error("source.expire_days", "a delta source needs expire_days, nothing else closes its records".into()));
    }
    for (name, flow) in &m.flows {
        let at = format!("flows.{name}");
        for field in &flow.approve {
            if !flow.inputs.contains_key(field) {
                out.push(error(&format!("{at}.approve"), format!("{field:?} is not a declared input")));
            }
        }
        if flow.is_final && flow.approve.is_empty() {
            out.push(error(&at, "has a final step but no approve fields, the user must see what gets sent".into()));
        }
        if !flow.approve.is_empty() && !flow.is_final {
            out.push(warning(&at, "has approve fields but no final step".into()));
        }
        if flow.main_world {
            out.push(warning(&at, "reads the page main world, reviewed by hand".into()));
        }
        if let Some(dir) = dir {
            let path = dir.join(&flow.file);
            match std::fs::read_to_string(&path) {
                Ok(src) if !exports(&src, name) => out.push(error(&format!("{at}.file"), format!("{} has no export named {name}", flow.file))),
                Ok(_) => {}
                Err(_) => out.push(error(&format!("{at}.file"), format!("{} not found", flow.file))),
            }
        }
    }
    for (name, auth) in &m.auth {
        if let Auth::LoginFlow { flow, .. } = auth
            && !m.flows.contains_key(flow)
        {
            out.push(error(&format!("auth.{name}.flow"), format!("flow {flow:?} is not declared")));
        }
    }
    if let Some(tests) = &m.tests {
        for (i, r) in tests.replay.iter().enumerate() {
            if !m.flows.contains_key(&r.flow) {
                out.push(error(&format!("tests.replay[{i}].flow"), format!("flow {:?} is not declared", r.flow)));
            }
        }
        for name in &tests.dry_run {
            match m.flows.get(name) {
                None => out.push(error("tests.dry_run", format!("flow {name:?} is not declared"))),
                Some(f) if !f.is_final => out.push(error("tests.dry_run", format!("flow {name:?} has no final step to stop before"))),
                Some(_) => {}
            }
        }
    }
    if let Some(health) = &m.health {
        for (name, inputs) in &health.inputs {
            let Some(flow) = m.flows.get(name) else {
                out.push(error(&format!("health.inputs.{name}"), "flow is not declared".into()));
                continue;
            };
            for (input, decl) in &flow.inputs {
                if !decl.optional && !inputs.contains_key(input) {
                    out.push(error(&format!("health.inputs.{name}"), format!("misses required input {input:?}")));
                }
            }
        }
    }
    out
}

/// A text level check until the publish pipeline parses the TypeScript.
fn exports(src: &str, name: &str) -> bool {
    [format!("export async function {name}("), format!("export function {name}("), format!("export const {name} ")]
        .iter()
        .any(|needle| src.contains(needle.as_str()))
}

fn is_month(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 7 && b[4] == b'-' && b.iter().enumerate().all(|(i, c)| i == 4 || c.is_ascii_digit())
}

fn error(path: &str, message: String) -> Problem {
    Problem { path: path.into(), message, warning: false }
}

fn warning(path: &str, message: String) -> Problem {
    Problem { path: path.into(), message, warning: true }
}
