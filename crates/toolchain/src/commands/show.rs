//! One declaration with its body, and who uses it, without opening files.
use ray_compiler as compiler;
use ray_syntax::ast::ItemKind;
use std::process::ExitCode;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let callers = args.iter().any(|a| a == "--callers");
    let names: Vec<&String> = args.iter().filter(|a| *a != "--callers").collect();
    let [wanted] = names[..] else { return Err("usage: rayline show name [--callers]".into()) };
    let target = compiler::open(None)?;
    let map = &target.loaded.map;
    let input = &target.loaded.input;
    // The index is only built when someone asks who uses a name.
    let index = callers.then(|| ray_check::analyse(input).1);
    let mut found = false;
    for module in input.modules.iter().filter(|m| m.package == 0) {
        let path = module.path.join(".");
        for item in &module.ast.items {
            let (name, name_span) = match &item.kind {
                ItemKind::Type(decl) => (&decl.name, decl.name_span),
                ItemKind::Function(f) => (&f.name, f.name_span),
                ItemKind::Constant { name, name_span, .. } => (name, *name_span),
                ItemKind::Test(_) => continue,
            };
            if name != wanted && *wanted != format!("{path}.{name}") {
                continue;
            }
            found = true;
            let (line, _) = map.position(item.span);
            println!("// {}:{line}", map.file(module.file).path.display());
            for line in item.doc.iter().flat_map(|d| d.lines()) {
                println!("/// {line}");
            }
            println!("{}\n", map.snippet(item.span).trim_end());
            let Some(index) = &index else { continue };
            let uses: Vec<_> = index
                .symbols
                .iter()
                .enumerate()
                .filter(|(_, s)| s.definition == Some(name_span))
                .flat_map(|(symbol, _)| index.uses(symbol))
                .filter(|o| !o.is_definition)
                .collect();
            println!("// used in {} places", uses.len());
            for occurrence in uses {
                let file = map.file(occurrence.span.file);
                let (line, _) = map.position(occurrence.span);
                let text = file.text.lines().nth(line.saturating_sub(1)).unwrap_or_default().trim();
                println!("{}:{line}: {text}", file.path.display());
            }
            println!();
        }
    }
    if !found {
        return Err(format!("this package declares nothing called `{wanted}`"));
    }
    Ok(ExitCode::SUCCESS)
}
