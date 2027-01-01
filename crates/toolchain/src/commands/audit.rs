//! Permissions, dynamic destinations and differences, for people and agents.
use ray_compiler as compiler;
use ray_source::Diagnostic;
use serde_json::json;
use std::path::Path;
use std::process::ExitCode;

/// File, line and column: each load has its own source map.
type Place = (String, usize, usize);

#[derive(Default)]
struct Audit {
    packages: Vec<compiler::AuditPackage>,
    functions: Vec<(Place, compiler::AuditFunction)>,
    dynamic: Vec<(Place, compiler::AuditDynamic)>,
}

impl Audit {
    /// Adds what a load says, or returns its errors. From a task's load only
    /// the task's own functions are listed: the rest is the project's.
    fn add(&mut self, loaded: &ray_project::Loaded, task: Option<&Path>) -> Option<Vec<Diagnostic>> {
        let (report, diagnostics) = compiler::audit(loaded);
        let errors: Vec<_> = diagnostics.into_iter().filter(|d| d.severity == ray_source::Severity::Error).collect();
        if !errors.is_empty() {
            return Some(errors);
        }
        let place = |span: ray_source::Span| {
            let (line, column) = loaded.map.position(span);
            (loaded.map.file(span.file).path.clone(), line, column)
        };
        // The map may name a file from the current directory.
        let own = |path: &Path| task.is_none_or(|t| t.canonicalize().ok() == path.canonicalize().ok());
        for function in report.functions {
            let (path, line, column) = place(function.span);
            if own(&path) {
                self.functions.push(((path.display().to_string(), line, column), function));
            }
        }
        for dynamic in report.dynamic {
            let (path, line, column) = place(dynamic.span);
            if own(&path) {
                self.dynamic.push(((path.display().to_string(), line, column), dynamic));
            }
        }
        for package in report.packages {
            let Some(known) = self.packages.iter_mut().find(|p| p.name == package.name) else {
                self.packages.push(package);
                continue;
            };
            for (into, from) in [(&mut known.declared, package.declared), (&mut known.blocked, package.blocked)] {
                into.extend(from);
                into.sort();
                into.dedup();
            }
            // An entry is extra only when nothing anywhere uses it.
            known.extra_allowed.retain(|entry| package.extra_allowed.contains(entry));
        }
        None
    }
}

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let json = args.iter().any(|a| a == "--json");
    let rest: Vec<String> = args.iter().filter(|a| *a != "--json").cloned().collect();
    let file = super::file_argument(&rest)?;
    let target = compiler::open(file.as_deref())?;
    let mut audit = Audit::default();
    let mut failed = audit.add(&target.loaded, None);
    let mut failed_task = None;
    // Tasks are programs of the project too; a lone file has none.
    if file.is_none() && failed.is_none() {
        for task in super::task::all_files(&target.root) {
            let package = task.parent().and_then(std::path::Path::parent).unwrap_or(&target.root);
            let mut graph = ray_project::resolve(package)?;
            graph.entry = Some(task.clone());
            let loaded = ray_project::load(&graph)?;
            failed = audit.add(&loaded, Some(&task));
            if failed.is_some() {
                failed_task = Some(loaded);
                break;
            }
        }
    }
    if let Some(errors) = failed {
        let map = &failed_task.as_ref().unwrap_or(&target.loaded).map;
        if json {
            super::emit_json(json!({
                "ok": false,
                "diagnostics": super::diagnostics_json(map, &errors),
                "packages": [],
                "functions": [],
                "dynamic": [],
            }));
        } else {
            compiler::report(map, &errors);
        }
        return Ok(ExitCode::FAILURE);
    }
    let report = audit;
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
            .map(|((file, line, column), f)| {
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
            .map(|((file, line, column), d)| {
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
        for ((file, line, _), function) in &report.functions {
            let declared = if function.declared.is_empty() { "none".into() } else { function.declared.join(", ") };
            let required = if function.required.is_empty() { "none".into() } else { function.required.join(", ") };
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
        for ((file, line, _), dynamic) in &report.dynamic {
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
