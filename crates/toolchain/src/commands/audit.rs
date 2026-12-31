//! Permissions, dynamic destinations and differences, for people and agents.
use ray_compiler as compiler;
use serde_json::json;
use std::process::ExitCode;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let json = args.iter().any(|a| a == "--json");
    let rest: Vec<String> = args.iter().filter(|a| *a != "--json").cloned().collect();
    let file = super::file_argument(&rest)?;
    let target = compiler::open(file.as_deref())?;
    let (report, diagnostics) = compiler::audit(&target.loaded);
    let errors: Vec<_> = diagnostics.into_iter().filter(|d| d.severity == ray_source::Severity::Error).collect();
    if !errors.is_empty() {
        if json {
            super::emit_json(json!({
                "ok": false,
                "diagnostics": super::diagnostics_json(&target.loaded.map, &errors),
                "packages": [],
                "functions": [],
                "dynamic": [],
            }));
        } else {
            compiler::report(&target.loaded.map, &errors);
        }
        return Ok(ExitCode::FAILURE);
    }
    let map = &target.loaded.map;
    let place = |span: ray_source::Span| {
        let (line, column) = map.position(span);
        (map.file(span.file).path.display().to_string(), line, column)
    };
    if json {
        let packages: Vec<_> = report
            .packages
            .iter()
            .map(|p| {
                json!({
                    "name": p.name,
                    "allowed": p.allowed,
                    "declared": p.declared,
                    "blocked": p.blocked,
                    "extraAllowed": p.extra_allowed,
                })
            })
            .collect();
        let functions: Vec<_> = report
            .functions
            .iter()
            .map(|f| {
                let (file, line, column) = place(f.span);
                json!({
                    "package": f.package,
                    "module": f.module,
                    "name": f.name,
                    "file": file,
                    "line": line,
                    "column": column,
                    "declared": f.declared,
                    "required": f.required,
                    "unusedDeclared": f.unused_declared,
                    "missingDeclared": f.missing_declared,
                })
            })
            .collect();
        let dynamic: Vec<_> = report
            .dynamic
            .iter()
            .map(|d| {
                let (file, line, column) = place(d.span);
                json!({
                    "package": d.package,
                    "module": d.module,
                    "function": d.function,
                    "permission": d.permission,
                    "file": file,
                    "line": line,
                    "column": column,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "ok": true,
                "diagnostics": [],
                "packages": packages,
                "functions": functions,
                "dynamic": dynamic,
            }))
            .unwrap_or_default()
        );
    } else {
        println!("Permissions:");
        for function in &report.functions {
            let declared = if function.declared.is_empty() { "none".into() } else { function.declared.join(", ") };
            let required = if function.required.is_empty() { "none".into() } else { function.required.join(", ") };
            let (file, line, _) = place(function.span);
            println!("  {file}:{line} {}.{}: declared {declared}; required {required}", function.module, function.name);
            if !function.unused_declared.is_empty() {
                println!("    unused declared: {}", function.unused_declared.join(", "));
            }
            if !function.missing_declared.is_empty() {
                println!("    missing declared: {}", function.missing_declared.join(", "));
            }
        }
        println!("Dynamic destinations:");
        if report.dynamic.is_empty() {
            println!("  none");
        }
        for dynamic in &report.dynamic {
            let (file, line, _) = place(dynamic.span);
            println!(
                "  {file}:{line} {}.{}: `{}` target is only known at run time",
                dynamic.module, dynamic.function, dynamic.permission
            );
        }
        println!("Differences:");
        for package in &report.packages {
            match &package.allowed {
                None => println!("  {}: unrestricted while developed", package.name),
                Some(allowed) => {
                    println!(
                        "  {}: allowed [{}]; declared [{}]",
                        package.name,
                        allowed.join(", "),
                        package.declared.join(", ")
                    );
                }
            }
            if !package.blocked.is_empty() {
                println!("    blocked: {}", package.blocked.join(", "));
            }
            if !package.extra_allowed.is_empty() {
                println!("    extra allowed: {}", package.extra_allowed.join(", "));
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}
