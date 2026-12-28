use crate::env::Env;
use rose_source::{Diagnostic, Span};

pub fn check_unused(env: &mut Env) {
    let mut unused = Vec::new();
    for (module, imports) in env.imports.iter().enumerate() {
        if env.input.unchanged.contains(&module) {
            continue;
        }
        for (prefix, (_, span)) in imports {
            if !env.used_imports.contains(&(module, prefix.clone())) {
                unused.push((prefix.clone(), *span));
            }
        }
    }
    for (prefix, span) in unused {
        env.report(
            Diagnostic::error("unused", span, format!("the import `{prefix}` is never used"))
                .help("delete it")
                .fix(span, ""),
        );
    }
    let mut names: Vec<(&String, Span, Span)> = env
        .imported
        .iter()
        .filter(|((module, _), imported)| !imported.used && !env.input.unchanged.contains(module))
        .map(|((_, name), imported)| (name, imported.span, imported.removal))
        .collect();
    names.sort_by_key(|n| (n.1.file, n.1.start));
    let unused: Vec<Diagnostic> = names
        .into_iter()
        .map(|(name, span, removal)| {
            Diagnostic::error("unused", span, format!("`{name}` is imported and never used"))
                .help("delete it")
                .fix(removal, "")
        })
        .collect();
    for diagnostic in unused {
        env.report(diagnostic);
    }
}
