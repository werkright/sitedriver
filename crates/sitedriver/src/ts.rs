//! Loads a TypeScript flow file without a JS toolchain: oxc strips the types, files it imports by a relative path become
//! function scopes in front of it, then the exported declarations become CommonJS assignments, the module shape the
//! sandbox evaluates. The result is one file that runs without the others.

use anyhow::{Context, Result, bail};
use oxc::allocator::{Allocator, TakeIn};
use oxc::ast::ast::{ImportDeclarationSpecifier, Statement};
use oxc::codegen::Codegen;
use oxc::parser::Parser;
use oxc::semantic::SemanticBuilder;
use oxc::span::SourceType;
use oxc::transformer::{TransformOptions, Transformer};
use oxc_ecmascript::BoundNames;
use std::path::{Path, PathBuf};

/// The flow file as CommonJS JavaScript. Plain `.js` and `.cjs` files are read as they are.
pub fn load(path: &Path) -> Result<String> {
    if path.extension().is_some_and(|e| e == "js" || e == "cjs") {
        return std::fs::read_to_string(path).with_context(|| path.display().to_string());
    }
    Ok(bundle(path)?.0)
}

/// The names a TypeScript flow file exports.
pub fn exports(path: &Path) -> Result<Vec<String>> {
    Ok(bundle(path)?.1)
}

fn bundle(path: &Path) -> Result<(String, Vec<String>)> {
    let mut modules = Modules::default();
    let (code, names) = modules.compile(path).with_context(|| path.display().to_string())?;
    let assigned: String = names.iter().map(|n| format!("exports.{n} = {n};\n")).collect();
    Ok((format!("{}{code}\n{assigned}", modules.code), names))
}

/// The imported files, each once, in the order they have to run.
#[derive(Default)]
struct Modules {
    code: String,
    done: Vec<(PathBuf, Vec<String>)>,
    open: Vec<PathBuf>,
}

impl Modules {
    /// The number of an imported file in `done`.
    fn add(&mut self, path: &Path) -> Result<usize> {
        let path = path.canonicalize().with_context(|| path.display().to_string())?;
        if let Some(n) = self.done.iter().position(|(p, _)| *p == path) {
            return Ok(n);
        }
        if self.open.contains(&path) {
            bail!("{} imports itself through another file", path.display());
        }
        self.open.push(path.clone());
        let (code, names) = self.compile(&path).with_context(|| path.display().to_string())?;
        self.open.pop();
        let n = self.done.len();
        self.code += &format!("const __module{n} = (() => {{\n{code}\nreturn {{ {} }};\n}})();\n", names.join(", "));
        self.done.push((path, names));
        Ok(n)
    }

    /// One file as JavaScript without imports and exports, and the names it exports.
    fn compile(&mut self, path: &Path) -> Result<(String, Vec<String>)> {
        let text = std::fs::read_to_string(path)?;
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, &text, SourceType::from_path(path).unwrap_or_else(|_| SourceType::ts())).parse();
        if let Some(e) = parsed.diagnostics.first() {
            bail!("{e}");
        }
        let mut program = parsed.program;
        let scoping = SemanticBuilder::new().build(&program).semantic.into_scoping();
        // Drops imports of types too, only values are left to resolve.
        let done = Transformer::new(&allocator, path, &TransformOptions::default()).build_with_scoping(scoping, &mut program);
        if let Some(e) = done.diagnostics.first() {
            bail!("{e}");
        }
        let (mut names, mut imported) = (Vec::new(), String::new());
        for statement in &mut program.body {
            if let Statement::ExportDeclaration(export) = statement {
                export.declaration.bound_names(&mut |id| names.push(id.name.to_string()));
                *statement = Statement::from(export.declaration.take_in(&&allocator));
            } else if let Statement::ImportDeclaration(import) = statement {
                let source = import.source.value.as_str().unwrap_or_default();
                if !source.starts_with("./") && !source.starts_with("../") {
                    bail!("{source:?} is no relative path, flows import only files next to them");
                }
                let file = path.parent().unwrap_or(Path::new(".")).join(source);
                let n = self.add(&if file.extension().is_some_and(|e| e == "ts") { file } else { PathBuf::from(format!("{}.ts", file.display())) })?;
                for specifier in import.specifiers.iter().flatten() {
                    let ImportDeclarationSpecifier::ImportSpecifier(s) = specifier else { bail!("import from {source:?} by name") };
                    let name = s.imported.name();
                    if !self.done[n].1.iter().any(|e| *e == name.as_str()) {
                        bail!("{source:?} exports no {name}");
                    }
                    imported += &format!("const {} = __module{n}.{name};\n", s.local.name);
                }
            } else if statement.is_module_declaration() {
                bail!("flows may only export functions and constants by name");
            }
        }
        program.body.retain(|s| !matches!(s, Statement::ImportDeclaration(_)));
        Ok((imported + &Codegen::new().build(&program).code, names))
    }
}
