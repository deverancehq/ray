//! Signatures and `///` comments, so that nobody has to read a whole file.
use crate::frontend;
use rose_syntax::ast::{ItemKind, TypeDef};
use std::process::ExitCode;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let wanted = match args {
        [] => None,
        [name] => Some(name.as_str()),
        _ => return Err("usage: roseline doc [module or name]".into()),
    };
    let target = frontend::open(None)?;
    let map = &target.loaded.map;
    let input = &target.loaded.input;
    let mut found = false;
    for module in &input.modules {
        let package = &input.packages[module.package].name;
        let name = module.path.join(".");
        // Only what others can use, except inside the package being worked on.
        let own = module.package == 0;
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
                [item_name.as_str(), name.as_str(), package.as_str()].contains(&w)
                    || w == format!("{name}.{item_name}")
            });
            if !selected || (!own && !item.public) {
                continue;
            }
            found = true;
            println!("// {package}/{name}");
            for line in item.doc.iter().flat_map(|d| d.lines()) {
                println!("/// {line}");
            }
            println!("{signature}\n");
        }
    }
    if !found {
        return Err(format!("there is nothing public called `{}`", wanted.unwrap_or("(nothing)")));
    }
    Ok(ExitCode::SUCCESS)
}
