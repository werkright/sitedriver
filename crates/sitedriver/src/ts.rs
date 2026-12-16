//! Loads a TypeScript flow file without a JS toolchain: oxc strips the types, then top level `export`s become
//! CommonJS assignments, the module shape the sandbox evaluates. Flows are single files without imports.

use anyhow::{Context, Result, bail};
use oxc::allocator::Allocator;
use oxc::codegen::Codegen;
use oxc::parser::Parser;
use oxc::semantic::SemanticBuilder;
use oxc::span::SourceType;
use oxc::transformer::{TransformOptions, Transformer};
use regex::Regex;
use std::path::Path;
use std::sync::LazyLock;

static EXPORT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^export (async function|function|const|let|class) ([A-Za-z_$][\w$]*)").unwrap());

/// The flow file as CommonJS JavaScript. Plain `.js` and `.cjs` files are read as they are.
pub fn load(path: &Path) -> Result<String> {
    let text = std::fs::read_to_string(path).with_context(|| path.display().to_string())?;
    if path.extension().is_some_and(|e| e == "js" || e == "cjs") {
        return Ok(text);
    }
    let allocator = Allocator::default();
    let source_type = SourceType::from_path(path).unwrap_or_else(|_| SourceType::ts());
    let parsed = Parser::new(&allocator, &text, source_type).parse();
    if let Some(e) = parsed.diagnostics.first() {
        bail!("{}: {e}", path.display());
    }
    let mut program = parsed.program;
    let scoping = SemanticBuilder::new().build(&program).semantic.into_scoping();
    let done = Transformer::new(&allocator, path, &TransformOptions::default()).build_with_scoping(scoping, &mut program);
    if let Some(e) = done.diagnostics.first() {
        bail!("{}: {e}", path.display());
    }
    commonjs(&Codegen::new().build(&program).code).with_context(|| path.display().to_string())
}

fn commonjs(code: &str) -> Result<String> {
    let mut names = Vec::new();
    let body = EXPORT.replace_all(code, |c: &regex::Captures| {
        names.push(c[2].to_string());
        format!("{} {}", &c[1], &c[2])
    });
    if body.lines().any(|l| l.starts_with("export ") || l.starts_with("import ")) {
        bail!("flows may only export functions and constants by name and import nothing");
    }
    let exports: String = names.iter().map(|n| format!("exports.{n} = {n};\n")).collect();
    Ok(format!("{body}\n{exports}"))
}
