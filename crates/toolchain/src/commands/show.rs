//! One declaration with its body, and who uses it, without opening files.
use ray_compiler as compiler;
use ray_syntax::ast::ItemKind;
use serde_json::json;
use std::process::ExitCode;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let (json, args) = super::take_json(args);
    let callers = args.iter().any(|a| a == "--callers");
    let names: Vec<&String> = args.iter().filter(|a| *a != "--callers").collect();
    let [wanted] = names[..] else { return Err("usage: rayline show name [--callers] [--json]".into()) };
    let target = compiler::open(None)?;
    let map = &target.loaded.map;
    let input = &target.loaded.input;
    // The index is only built when someone asks who uses a name.
    let index = callers.then(|| ray_check::analyse(input).1);
    let mut found = Vec::new();
    for module in input.modules.iter().filter(|m| input.packages[m.package].tests) {
        let path = module.path.join(".");
        // As an import names it: the package alone for its `index`.
        let package = &input.packages[module.package].name;
        let imported = if path == "index" { package.clone() } else { format!("{package}.{path}") };
        for item in &module.ast.items {
            let (name, name_span) = match &item.kind {
                ItemKind::Type(decl) => (&decl.name, decl.name_span),
                ItemKind::Function(f) => (&f.name, f.name_span),
                ItemKind::Constant { name, name_span, .. } => (name, *name_span),
                ItemKind::Test(_) => continue,
            };
            if name != wanted && ![&path, &imported].iter().any(|from| *wanted == format!("{from}.{name}")) {
                continue;
            }
            let (line, _) = map.position(item.span);
            let file = map.file(module.file).path.display().to_string();
            let doc: Vec<&str> = item.doc.iter().flat_map(|d| d.lines()).collect();
            let source = map.snippet(item.span).trim_end();
            if !json {
                println!("// {file}:{line}");
                for line in &doc {
                    println!("/// {line}");
                }
                println!("{source}\n");
            }
            let mut declaration = json!({ "path": file, "line": line, "doc": doc.join("\n"), "source": source });
            if let Some(index) = &index {
                let uses: Vec<_> = index
                    .symbols
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.definition == Some(name_span))
                    .flat_map(|(symbol, _)| index.uses(symbol))
                    .filter(|o| !o.is_definition)
                    .map(|occurrence| {
                        let file = map.file(occurrence.span.file);
                        let (line, _) = map.position(occurrence.span);
                        let text = file.text.lines().nth(line.saturating_sub(1)).unwrap_or_default().trim();
                        (file.path.display().to_string(), line, text)
                    })
                    .collect();
                if !json {
                    println!("// used in {} places", uses.len());
                    for (path, line, text) in &uses {
                        println!("{path}:{line}: {text}");
                    }
                    println!();
                }
                declaration["uses"] =
                    uses.iter().map(|(path, line, text)| json!({ "path": path, "line": line, "text": text })).collect();
            }
            found.push(declaration);
        }
    }
    if found.is_empty() {
        return Err(format!("this package declares nothing called `{wanted}`"));
    }
    if json {
        super::emit_data("declarations", json!(found));
    }
    Ok(ExitCode::SUCCESS)
}
