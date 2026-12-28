use crate::env::Env;
use rose_source::Diagnostic;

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
}
