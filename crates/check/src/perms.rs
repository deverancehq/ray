//! Permission lists and the bounds that dependencies may not exceed.
use crate::env::{Env, Perm};
use crate::index::SymbolKind;
use ray_source::{Diagnostic, Span};
use ray_syntax::ast::Permission;

pub const NAMES: &[&str] =
    &["console", "files", "network", "listen", "environment", "process", "clock", "random", "ffi"];

fn explain(permission: &str) -> Option<&'static str> {
    Some(match permission {
        "console" => "Reading from and writing to the terminal.",
        "files" => "Reading and writing files.",
        "network" => "Connecting to other machines and Unix sockets; `network(\"host\")` or `network(\"unix:path\")` limits it to one.",
        "listen" => "Accepting connections.",
        "environment" => "Reading environment variables.",
        "process" => "Running other programs and ending this one.",
        "clock" => "Reading the time and waiting.",
        "random" => "Getting random values.",
        "ffi" => "Calling foreign C functions; this bypasses Ray's memory safety.",
        _ => return None,
    })
}

pub fn declared(env: &mut Env, list: &[Permission]) -> Vec<Perm> {
    let mut out = Vec::new();
    for p in list {
        if let Some(explained) = explain(&p.name) {
            let at = Span { end: p.span.start + p.name.len() as u32, ..p.span };
            let detail = format!("permission {}", p.name);
            env.record_builtin_at(at, SymbolKind::Module, &detail, Some(explained));
        }
        if !NAMES.contains(&p.name.as_str()) {
            let at = Span { end: p.span.start + p.name.len() as u32, ..p.span };
            env.report(
                Diagnostic::error("permission", p.span, format!("there is no permission `{}`", p.name))
                    .note(format!("the permissions are: {}", NAMES.join(", ")))
                    .did_you_mean(at, &p.name, NAMES.iter().copied()),
            );
            // Go on as if it were the likely one, not to report its absence too.
            let meant = ray_source::closest(&p.name, NAMES.iter().copied());
            out.push(Perm { name: meant.unwrap_or(&p.name).to_string(), host: p.host.clone() });
            continue;
        } else if p.host.is_some() && !["network", "files", "process"].contains(&p.name.as_str()) {
            let message = "only `network`, `files` and `process` can be limited";
            env.report(Diagnostic::error("permission", p.span, message));
        }
        // Hosts ignore case; paths and programs do not.
        let lower = p.name == "network" && !p.host.as_deref().is_some_and(|h| h.starts_with("unix:"));
        let host = p.host.as_deref().map(|h| if lower { h.to_lowercase() } else { h.to_string() });
        out.push(Perm { name: p.name.clone(), host });
    }
    out
}

pub fn covers(declared: &[Perm], need: &Perm) -> bool {
    declared.iter().any(|d| {
        d.name == need.name
            && match (&d.host, &need.host) {
                (None, _) => true,
                (Some(allowed), Some(wanted)) if d.name == "files" => inside(wanted, allowed),
                (allowed, wanted) => allowed == wanted,
            }
    })
}

/// `path` is `allowed` or below it, as written; links are followed when the
/// program runs.
fn inside(path: &str, allowed: &str) -> bool {
    let parts = |text: &str| {
        let mut out = vec![if text.starts_with('/') { "/" } else { "." }.to_string()];
        for part in text.trim_end_matches("/**").split('/') {
            match part {
                "" | "." => {}
                ".." if out.len() > 1 && out.last().is_some_and(|p| p != "..") => {
                    out.pop();
                }
                part => out.push(part.to_string()),
            }
        }
        out
    };
    let (path, allowed) = (parts(path), parts(allowed));
    path.starts_with(&allowed) && !path[allowed.len()..].iter().any(|p| p == "..")
}

pub fn show(p: &Perm) -> String {
    match &p.host {
        Some(h) => format!("{}(\"{h}\")", p.name),
        None => p.name.clone(),
    }
}

/// Host of a URL whose authority is fully known at compile time.
pub fn literal_host(prefix: &str, complete: bool) -> Option<String> {
    let rest = ["https://", "http://", "wss://", "ws://"].iter().find_map(|scheme| prefix.strip_prefix(scheme))?;
    let authority = match rest.find(['/', '?', '#']) {
        Some(end) => &rest[..end],
        None if complete => rest,
        None => return None,
    };
    let host = authority.rsplit('@').next().unwrap_or(authority);
    // `[::1]:80` keeps its colons; only what follows the bracket is the port.
    let name = match host.strip_prefix('[') {
        Some(inside) => inside.split(']').next().unwrap_or(inside),
        None => host.split(':').next().unwrap_or(host),
    };
    Some(name.to_lowercase())
}

pub fn check_allow(env: &mut Env) {
    let mut exceeded: Vec<(usize, Perm, Span)> = Vec::new();
    for (id, signature) in env.signatures.iter().enumerate() {
        let Some(allow) = &env.input.packages[signature.package].allow else { continue };
        let allowed: Vec<Perm> = allow
            .iter()
            .map(|a| match a.split_once(':') {
                Some((name, host)) => Perm { name: name.into(), host: Some(host.into()) },
                None => Perm { name: a.clone(), host: None },
            })
            .collect();
        for need in &signature.uses {
            if !covers(&allowed, need) {
                exceeded.push((signature.package, need.clone(), env.program.functions[id].span));
            }
        }
    }
    for (package, need, span) in exceeded {
        let name = env.input.packages[package].name.clone();
        let entry = need.host.as_ref().map_or(need.name.clone(), |h| format!("{}:{h}", need.name));
        env.report(
            Diagnostic::error("permission", span, format!("`{name}` asks for `{}`, which is not allowed", show(&need)))
                .help(format!("if you trust it, add \"{entry}\" to its `allow` in rayline.toml")),
        );
    }
}
