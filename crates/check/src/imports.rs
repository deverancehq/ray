use crate::env::Env;
use ray_source::{Diagnostic, Span};

pub fn check_unused(env: &mut Env) {
    // What a test file uses of its module's imports counts for the module.
    let lent: Vec<(usize, String)> = env
        .used_imports
        .iter()
        .filter_map(|(module, prefix)| Some((*env.parents.get(module)?, prefix.clone())))
        .collect();
    env.used_imports.extend(lent);
    let mut unused = Vec::new();
    for (module, imports) in env.imports.iter().enumerate() {
        if env.unchanged.contains(&module) {
            continue;
        }
        let inherited = env.parents.get(&module).map(|&parent| &env.imports[parent]);
        for (prefix, (_, span)) in imports {
            // Borrowed from the module, which answers for it.
            if inherited.is_some_and(|all| all.get(prefix).is_some_and(|other| other.1 == *span)) {
                continue;
            }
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
        .filter(|((module, _), imported)| !imported.used && !env.unchanged.contains(module))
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
