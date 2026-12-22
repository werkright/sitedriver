//! Loads a TypeScript flow file without a JS toolchain: oxc strips the types, then the exported declarations become
//! CommonJS assignments, the module shape the sandbox evaluates. Flows are single files without imports.

use anyhow::{Context, Result, bail};
use oxc::allocator::{Allocator, TakeIn};
use oxc::ast::ast::Statement;
use oxc::codegen::Codegen;
use oxc::parser::Parser;
use oxc::semantic::SemanticBuilder;
use oxc::span::SourceType;
use oxc::transformer::{TransformOptions, Transformer};
use oxc_ecmascript::BoundNames;
use std::path::Path;

/// The flow file as CommonJS JavaScript. Plain `.js` and `.cjs` files are read as they are.
pub fn load(path: &Path) -> Result<String> {
    let text = std::fs::read_to_string(path).with_context(|| path.display().to_string())?;
    if path.extension().is_some_and(|e| e == "js" || e == "cjs") {
        return Ok(text);
    }
    Ok(compile(path, &text).with_context(|| path.display().to_string())?.0)
}

/// The names a TypeScript flow file exports.
pub fn exports(path: &Path) -> Result<Vec<String>> {
    Ok(compile(path, &std::fs::read_to_string(path)?)?.1)
}

fn compile(path: &Path, text: &str) -> Result<(String, Vec<String>)> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, text, SourceType::from_path(path).unwrap_or_else(|_| SourceType::ts())).parse();
    if let Some(e) = parsed.diagnostics.first() {
        bail!("{e}");
    }
    let mut program = parsed.program;
    let scoping = SemanticBuilder::new().build(&program).semantic.into_scoping();
    let done = Transformer::new(&allocator, path, &TransformOptions::default()).build_with_scoping(scoping, &mut program);
    if let Some(e) = done.diagnostics.first() {
        bail!("{e}");
    }
    let mut names = Vec::new();
    for statement in &mut program.body {
        if let Statement::ExportDeclaration(export) = statement {
            export.declaration.bound_names(&mut |id| names.push(id.name.to_string()));
            *statement = Statement::from(export.declaration.take_in(&&allocator));
        } else if statement.is_module_declaration() {
            bail!("flows may only export functions and constants by name and import nothing");
        }
    }
    let assigned: String = names.iter().map(|n| format!("exports.{n} = {n};\n")).collect();
    Ok((format!("{}\n{assigned}", Codegen::new().build(&program).code), names))
}
