//! Signatures and `///` comments, so that nobody has to read a whole file.
use ray_compiler as compiler;
use ray_syntax::ast::{ItemKind, TypeDef};
use serde_json::json;
use std::process::ExitCode;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let (json, args) = super::take_json(args);
    let wanted = match &args[..] {
        [] => None,
        [name] => Some(name.as_str()),
        _ => return Err("usage: rayline doc [--json] [module or name]".into()),
    };
    let target = compiler::open(None)?;
    let map = &target.loaded.map;
    let input = &target.loaded.input;
    let mut found = Vec::new();
    for module in &input.modules {
        let package = &input.packages[module.package].name;
        let name = module.path.join(".");
        // Only what others can use, except inside the package being worked on.
        let own = input.packages[module.package].tests;
        for item in &module.ast.items {
            let (item_name, signature) = match &item.kind {
                ItemKind::Type(decl) => {
                    let text = map.snippet(item.span).to_string();
                    let text = if matches!(decl.def, TypeDef::Alias(_)) { text.trim_end().into() } else { text };
                    (decl.name.clone(), text)
                }
                ItemKind::Function(f) => {
                    let start = item.span.start;
                    let signature = &map.file(module.file).text[start as usize..f.signature_end as usize];
                    (f.name.clone(), signature.to_string())
                }
                ItemKind::Constant { name, .. } => (name.clone(), map.snippet(item.span).to_string()),
                ItemKind::Test(_) => continue,
            };
            let selected = wanted.is_none_or(|w| {
                [item_name.as_str(), name.as_str(), package.as_str()].contains(&w) || w == format!("{name}.{item_name}")
            });
            if !selected || (!own && !item.public) {
                continue;
            }
            let doc: Vec<&str> = item.doc.iter().flat_map(|d| d.lines()).collect();
            if !json {
                println!("// {package}/{name}");
                for line in &doc {
                    println!("/// {line}");
                }
                println!("{signature}\n");
            }
            found.push(json!({
                "package": package, "module": name, "name": item_name,
                "signature": signature, "doc": doc.join("\n"),
            }));
        }
    }
    if found.is_empty() {
        return Err(format!("there is nothing public called `{}`", wanted.unwrap_or("(nothing)")));
    }
    if json {
        super::emit_data("declarations", json!(found));
    }
    Ok(ExitCode::SUCCESS)
}
