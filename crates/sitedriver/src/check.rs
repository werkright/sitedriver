//! Rules the type system cannot express: one action per step, flows that exist, a final step only where it belongs.

use crate::spec::{FORMAT, Flow, SpecFile, Step, World};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub path: String,
    pub message: String,
    /// Warnings are reported but do not fail a check.
    pub warning: bool,
}

pub fn check(file: &SpecFile) -> Vec<Problem> {
    let mut out = Vec::new();
    if file.spec != FORMAT {
        out.push(error("spec", format!("is {:?}, this engine reads {FORMAT}", file.spec)));
    }
    for (name, flow) in &file.flows {
        check_flow(file, name, flow, &mut out);
    }
    for (name, auth) in &file.auth {
        if let crate::spec::Auth::LoginFlow { flow, .. } = auth
            && !file.flows.contains_key(flow)
        {
            out.push(error(&format!("auth.{name}.flow"), format!("flow {flow:?} is not defined in this file")));
        }
    }
    out
}

fn check_flow(file: &SpecFile, name: &str, flow: &Flow, out: &mut Vec<Problem>) {
    let path = format!("flows.{name}");
    if flow.steps.is_empty() {
        out.push(error(&path, "has no steps".into()));
    }
    let mut finals = 0;
    walk(file, &path, &flow.steps, &mut finals, out);
    if finals > 1 {
        out.push(error(&path, format!("has {finals} steps marked final, a dry run needs exactly one stop point")));
    }
    let browser = any(&flow.steps, &Step::uses_browser);
    if browser && !flow.needs.browser {
        out.push(error(&format!("{path}.needs.browser"), "must be true, the flow has browser or page_fetch steps".into()));
    }
}

fn walk(file: &SpecFile, path: &str, steps: &[Step], finals: &mut usize, out: &mut Vec<Problem>) {
    for (i, step) in steps.iter().enumerate() {
        let at = format!("{path}.steps[{i}]");
        let actions = step.actions();
        if actions.len() > 1 {
            out.push(error(&at, format!("has {} action keys ({}), a step takes at most one", actions.len(), actions.join(", "))));
        }
        if actions.is_empty() && step.capture.is_empty() && step.assert.is_none() && step.steps.is_empty() {
            out.push(error(&at, "does nothing, it needs an action, a capture or an assert".into()));
        }
        if step.is_final {
            *finals += 1;
        }
        if let Some(run) = &step.run
            && !file.flows.contains_key(run.flow())
        {
            out.push(error(&format!("{at}.run"), format!("flow {:?} is not defined in this file", run.flow())));
        }
        for (name, extract) in &step.capture {
            if extract.sources() != 1 {
                out.push(error(&format!("{at}.capture.{name}"), format!("needs exactly one source (jq, css, xpath, regex, header, cookie, storage or value), has {}", extract.sources())));
            }
        }
        if let Some(emit) = &step.emit {
            for (field, extract) in &emit.map {
                if extract.sources() != 1 {
                    out.push(error(&format!("{at}.emit.map.{field}"), format!("needs exactly one source, has {}", extract.sources())));
                }
            }
        }
        if let Some(eval) = &step.eval
            && eval.code.is_some() == eval.file.is_some()
        {
            out.push(error(&format!("{at}.browser.eval"), "needs exactly one of code or file".into()));
        }
        if step.eval.as_ref().is_some_and(|e| e.world == World::Main) {
            out.push(warning(&format!("{at}.browser.eval"), "runs in the main world, reviewed by hand".into()));
        }
        if step.script.is_some() {
            out.push(warning(&format!("{at}.script"), "uses the script escape hatch, reviewed by hand".into()));
        }
        if !step.steps.is_empty() && step.for_each.is_none() {
            out.push(error(&format!("{at}.steps"), "nested steps need a for_each".into()));
        }
        walk(file, &at, &step.steps, finals, out);
    }
}

fn any(steps: &[Step], f: &dyn Fn(&Step) -> bool) -> bool {
    steps.iter().any(|s| f(s) || any(&s.steps, f))
}

fn error(path: &str, message: String) -> Problem {
    Problem { path: path.into(), message, warning: false }
}

fn warning(path: &str, message: String) -> Problem {
    Problem { path: path.into(), message, warning: true }
}
