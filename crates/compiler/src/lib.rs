//! The Ray compiler: from a checked program to a native binary through clang.
mod artifact;
mod driver;
mod frontend;
mod manifest;
mod objects;
pub mod profile;
mod shards;

pub use driver::{
    compile, compile_instrumented, compile_with, restore_artifact, restore_prepared, Instrument, Profile,
};
pub use frontend::{check, check_with, diagnose, open, prepare_at, prepare_project, project, report, Prepared, Target};
pub use ray_check::BENCHMARK;
pub use ray_check::{AuditDynamic, AuditFunction, AuditPackage, AuditReport};
pub use ray_codegen::Entry;

/// Permissions, dynamic destinations and differences for a loaded target.
pub fn audit(loaded: &ray_project::Loaded) -> (AuditReport, ray_source::Diagnostics) {
    ray_check::audit(&loaded.input)
}

/// Human-readable copy plan for `build --explain-cost`.
pub fn explain_cost(target: &Target) -> Option<String> {
    let (program, diagnostics) = frontend::check(&target.loaded);
    let Some(program) = program else {
        frontend::report(&target.loaded.map, &diagnostics);
        return None;
    };
    let input = &target.loaded.input;
    let own: std::collections::HashSet<u32> =
        input.modules.iter().filter(|m| Some(m.package) != input.library_package).map(|m| m.file).collect();
    let sites: Vec<_> = ray_hir::copies(&program).into_iter().filter(|s| own.contains(&s.span.file)).collect();
    let map = &target.loaded.map;
    let mut out = format!(
        "copy plan for {}: {} potential {}\n",
        target.name,
        sites.len(),
        if sites.len() == 1 { "copy" } else { "copies" }
    );
    for site in &sites {
        let (line, column) = map.position(site.span);
        let file = map.file(site.span.file).path.display();
        out.push_str(&format!("  {}:{line}:{column} {}: {} — {}\n", file, site.function, site.ty, site.reason));
    }
    Some(out)
}
