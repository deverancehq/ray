//! Permissions, dynamic destinations and their differences.
use crate::env::{Env, Perm};
use crate::{perms, Input};
use ray_source::{Diagnostics, Span};
use ray_syntax::ast::ItemKind;
use std::collections::BTreeSet;

#[derive(Clone, Debug)]
pub struct AuditReport {
    pub packages: Vec<AuditPackage>,
    pub functions: Vec<AuditFunction>,
    pub dynamic: Vec<AuditDynamic>,
}

#[derive(Clone, Debug)]
pub struct AuditPackage {
    pub name: String,
    pub allowed: Option<Vec<String>>,
    pub declared: Vec<String>,
    /// Declared permissions that the package allowance does not cover.
    pub blocked: Vec<String>,
    /// Entries in `allow` that no declared permission uses.
    pub extra_allowed: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct AuditFunction {
    pub package: String,
    pub module: String,
    pub name: String,
    pub span: Span,
    pub declared: Vec<String>,
    pub required: Vec<String>,
    /// Declared permissions that no checked call required.
    pub unused_declared: Vec<String>,
    /// Required permissions not covered by the declaration.
    pub missing_declared: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct AuditDynamic {
    pub package: String,
    pub module: String,
    pub function: String,
    pub permission: String,
    pub span: Span,
}

struct Meta {
    package_index: usize,
    package: String,
    module: String,
    name: String,
    span: Span,
}

pub fn audit(input: &Input) -> (AuditReport, Diagnostics) {
    let env = crate::run_env(input, None, false, true);
    let report = report(&env);
    let (_, diagnostics, _) = crate::finish(env);
    (report, diagnostics)
}

fn parse_allow(entries: &[String]) -> Vec<Perm> {
    entries
        .iter()
        .map(|entry| match entry.split_once(':') {
            Some((name, host)) => Perm { name: name.into(), host: Some(host.into()) },
            None => Perm { name: entry.clone(), host: None },
        })
        .collect()
}

fn parse_permission(text: &str) -> Perm {
    if let Some((name, rest)) = text.split_once('(') {
        return Perm { name: name.into(), host: Some(rest.trim_end_matches(')').trim_matches('"').into()) };
    }
    match text.split_once(':') {
        Some((name, host)) => Perm { name: name.into(), host: Some(host.into()) },
        None => Perm { name: text.into(), host: None },
    }
}

/// A declaration with a narrower target still authorizes a dynamic target,
/// which the compiler guards at run time.
fn supplies(declared: &[Perm], need: &Perm) -> bool {
    perms::covers(declared, need) || (need.host.is_none() && declared.iter().any(|d| d.name == need.name))
}

fn uses_declared(required: &[Perm], need: &Perm) -> bool {
    required
        .iter()
        .any(|got| got.name == need.name && (need.host.is_none() || got.host.is_none() || got.host == need.host))
}

fn sorted(mut items: Vec<String>) -> Vec<String> {
    items.sort();
    items.dedup();
    items
}

fn report(env: &Env<'_>) -> AuditReport {
    let input = env.input;
    let library = input.library_package;
    let mut meta = Vec::new();
    let mut declared_by_package: Vec<Vec<Perm>> = vec![Vec::new(); input.packages.len()];
    let mut id = 0usize;
    for module in &input.modules {
        let package = &input.packages[module.package];
        let module_name = module.path.join(".");
        for item in &module.ast.items {
            let ItemKind::Function(f) = &item.kind else { continue };
            let signature = &env.signatures[id];
            let declared: Vec<Perm> =
                signature.uses.iter().map(|p| Perm { name: p.name.clone(), host: p.host.clone() }).collect();
            if Some(module.package) != library {
                declared_by_package[module.package].extend(declared.iter().cloned());
            }
            meta.push(Meta {
                package_index: module.package,
                package: package.name.clone(),
                module: module_name.clone(),
                name: f.name.clone(),
                span: f.name_span,
            });
            id += 1;
        }
    }

    let mut functions = Vec::new();
    for (id, entry) in meta.iter().enumerate() {
        if Some(entry.package_index) == library {
            continue;
        }
        let declared = &env.signatures[id].uses;
        let required = env.used_permissions.get(&id).cloned().unwrap_or_default();
        let declared_text: BTreeSet<String> = declared.iter().map(perms::show).collect();
        let required_text: BTreeSet<String> = required.iter().map(perms::show).collect();
        let unused_declared = declared.iter().filter(|need| !uses_declared(&required, need)).map(perms::show).collect();
        let missing_declared = required.iter().filter(|need| !supplies(declared, need)).map(perms::show).collect();
        functions.push(AuditFunction {
            package: entry.package.clone(),
            module: entry.module.clone(),
            name: entry.name.clone(),
            span: entry.span,
            declared: declared_text.into_iter().collect(),
            required: required_text.into_iter().collect(),
            unused_declared: sorted(unused_declared),
            missing_declared: sorted(missing_declared),
        });
    }

    let mut dynamic = Vec::new();
    for target in &env.dynamic_targets {
        let Some(function) = target.function else { continue };
        let Some(entry) = meta.get(function) else { continue };
        if Some(entry.package_index) == library {
            continue;
        }
        dynamic.push(AuditDynamic {
            package: entry.package.clone(),
            module: entry.module.clone(),
            function: entry.name.clone(),
            permission: target.permission.clone(),
            span: target.span,
        });
    }
    dynamic.sort_by_key(|d| (d.span.file, d.span.start));

    let mut packages = Vec::new();
    for (index, package) in input.packages.iter().enumerate() {
        if Some(index) == library {
            continue;
        }
        let declared_perms = &declared_by_package[index];
        let declared: BTreeSet<String> = declared_perms.iter().map(perms::show).collect();
        let (blocked, extra_allowed) = match &package.allow {
            None => (Vec::new(), Vec::new()),
            Some(entries) => {
                let allowed_perms = parse_allow(entries);
                let blocked = declared_perms
                    .iter()
                    .filter(|need| !perms::covers(&allowed_perms, need))
                    .map(perms::show)
                    .collect();
                let extra_allowed = entries
                    .iter()
                    .filter(|entry| {
                        let perm = parse_permission(entry);
                        !declared_perms.iter().any(|need| uses_declared(std::slice::from_ref(&perm), need))
                    })
                    .cloned()
                    .collect();
                (sorted(blocked), sorted(extra_allowed))
            }
        };
        packages.push(AuditPackage {
            name: package.name.clone(),
            allowed: package.allow.clone(),
            declared: declared.into_iter().collect(),
            blocked,
            extra_allowed,
        });
    }

    AuditReport { packages, functions, dynamic }
}
