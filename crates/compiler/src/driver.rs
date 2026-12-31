//! Checked program to native binary through clang.
use crate::frontend::{self, Target};
use ray_codegen::Entry;
use std::path::Path;
use std::process::Command;

#[derive(Clone, Copy)]
pub enum Profile {
    Debug,
    Release,
}

/// Compiles `target` into `output`. Prints diagnostics and returns `false` on errors.
/// `only` keeps the one test with that name.
pub fn compile(
    target: &Target,
    entry: Entry,
    profile: Profile,
    output: &Path,
    only: Option<&str>,
) -> Result<bool, String> {
    compile_with(target, entry, profile, output, only, false)
}

/// Like `compile`, optionally counting value copies at run time (`run --cost`).
pub fn compile_with(
    target: &Target,
    entry: Entry,
    profile: Profile,
    output: &Path,
    only: Option<&str>,
    cost: bool,
) -> Result<bool, String> {
    let (program, diagnostics) = frontend::check(&target.loaded);
    let Some(mut program) = program else {
        frontend::report(&target.loaded.map, &diagnostics);
        return Ok(false);
    };
    if entry == Entry::Main && program.main.is_none() {
        return Err("there is no `function main()` in source/main.ray".into());
    }
    if let Some(name) = only {
        program.tests.retain(|t| t.name == name);
        if program.tests.is_empty() {
            return Err(format!("there is no test \"{name}\""));
        }
    }
    let map = &target.loaded.map;
    let location = |span: ray_source::Span| {
        let (line, _) = map.position(span);
        format!("{}:{line}", map.file(span.file).path.display())
    };
    // Debug builds can be stepped through with `gdb` or `lldb`.
    let position = |span: ray_source::Span| {
        let (line, column) = map.position(span);
        (map.file(span.file).path.display().to_string(), line as u32, column as u32)
    };
    let debugging = matches!(profile, Profile::Debug).then_some(&position as ray_codegen::Position);
    let links = program.links.clone();
    let ir = ray_codegen::emit_with_cost(&program, entry, &location, debugging, cost);

    let cache = ray_project::cache_directory()?;
    // Release builds optimise across the program and the runtime at once, so
    // that list, map and counter operations are inlined into Ray code.
    let (optimisation, runtime_flags): (&[&str], &[&str]) = match profile {
        Profile::Debug => (&["-O0"], &["-O2"]),
        Profile::Release => (&["-O3", "-flto"], &["-O3", "-flto"]),
    };
    // For the tests: catches memory errors and undefined behaviour.
    let sanitize: &[&str] = match std::env::var_os("RAYLINE_SANITIZE") {
        Some(_) => &["-fsanitize=address,undefined", "-fno-sanitize-recover=undefined", "-g"],
        None => &[],
    };
    let runtime = ray_runtime::objects(&cache, &[runtime_flags, sanitize].concat())?;
    let source = output.with_extension("ll");
    let io = |e: std::io::Error| format!("{}: {e}", source.display());
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    std::fs::write(&source, ir).map_err(io)?;
    let mut clang = Command::new("clang");
    clang
        .args(optimisation)
        .arg("-Wno-override-module")
        .args(sanitize)
        .arg(&source)
        .args(["-x", "none"])
        .args(&runtime)
        .args(ray_runtime::LIBRARIES);
    for library in &links {
        if library.contains('/') || library.ends_with(".a") || library.ends_with(".so") {
            clang.arg(library);
            if let Some(parent) = Path::new(library).parent().filter(|p| !p.as_os_str().is_empty()) {
                clang.arg(format!("-Wl,-rpath,{}", parent.display()));
            }
        } else {
            clang.arg(format!("-l{library}"));
        }
    }
    let result =
        clang.arg("-o").arg(output).output().map_err(|e| format!("could not run clang (is it installed?): {e}"))?;
    if !result.status.success() {
        return Err(format!(
            "clang rejected the generated code; this is a Rayline bug ({}):\n{}",
            source.display(),
            String::from_utf8_lossy(&result.stderr)
        ));
    }
    Ok(true)
}
