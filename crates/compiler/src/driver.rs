//! Checked program to native binary through clang.
use crate::artifact;
use crate::frontend::{self, Target};
use crate::objects;
use crate::profile;
use ray_codegen::Entry;
use std::path::Path;
use std::process::Command;

#[derive(Clone, Copy)]
pub enum Profile {
    Debug,
    Release,
}

fn profile_name(profile: Profile) -> &'static str {
    match profile {
        Profile::Debug => "debug",
        Profile::Release => "release",
    }
}

fn entry_name(entry: Entry) -> &'static str {
    match entry {
        Entry::Main => "main",
        Entry::Tests => "tests",
    }
}

fn profile_flags(profile: Profile) -> (&'static [&'static str], &'static [&'static str]) {
    match profile {
        Profile::Debug => (&["-O0"], &["-O2"]),
        Profile::Release => (&["-O3", "-flto"], &["-O3", "-flto"]),
    }
}

fn sanitize_flags() -> &'static [&'static str] {
    match std::env::var_os("RAYLINE_SANITIZE") {
        Some(_) => &["-fsanitize=address,undefined", "-fno-sanitize-recover=undefined", "-g"],
        None => &[],
    }
}

fn recipe(profile: Profile, entry: Entry, only: Option<&str>, cost: bool) -> Result<String, String> {
    let (_, runtime_flags) = profile_flags(profile);
    let sanitize = sanitize_flags();
    let runtime = ray_runtime::fingerprint(&[runtime_flags, sanitize].concat())?;
    Ok(format!(
        "profile={};entry={};only={};cost={cost};sanitize={};runtime={runtime}",
        profile_name(profile),
        entry_name(entry),
        only.unwrap_or(""),
        sanitize.join(",")
    ))
}

/// Returns true when a verified cached binary was restored to `output`.
pub fn restore_artifact(
    target: &Target,
    entry: Entry,
    profile: Profile,
    output: &Path,
    only: Option<&str>,
    cost: bool,
) -> Result<bool, String> {
    if std::env::var_os("RAYLINE_NO_CACHE").is_some() {
        return Ok(false);
    }
    let recipe = recipe(profile, entry, only, cost)?;
    let key = profile::time("artifact_key", || artifact::key(target, &recipe));
    Ok(profile::time("artifact_lookup", || artifact::restore(target, &key, output)))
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
    let recipe = recipe(profile, entry, only, cost)?;
    let key = profile::time("artifact_key", || artifact::key(target, &recipe));
    if profile::time("artifact_lookup", || artifact::restore(target, &key, output)) {
        profile::metric("artifact_hit", 1);
        return Ok(true);
    }
    profile::metric("artifact_hit", 0);
    let (program, diagnostics) = profile::time("check", || frontend::check(&target.loaded));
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
    let (optimisation, runtime_flags) = profile_flags(profile);
    let sanitize = sanitize_flags();
    let reachable = ray_codegen::reachable_functions(&program, entry);
    profile::metric("program_functions", program.functions.len() as i64);
    profile::metric("functions", reachable.len() as i64);
    let shard_size: usize = std::env::var("RAYLINE_SHARD_SIZE").ok().and_then(|v| v.parse().ok()).unwrap_or(256);
    let sharded = std::env::var_os("RAYLINE_NO_CACHE").is_none() && shard_size > 0 && reachable.len() > shard_size;
    let cache = ray_project::cache_directory()?;
    let runtime = profile::time("runtime", || ray_runtime::objects(&cache, &[runtime_flags, sanitize].concat()))?;
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", output.display()))?;
    }
    let result = if sharded {
        let modules = profile::time("codegen", || {
            ray_codegen::emit_shards(&program, entry, &location, debugging, cost, shard_size)
        });
        profile::metric("shards", modules.len() as i64);
        profile::metric("ir_bytes", modules.iter().map(String::len).sum::<usize>() as i64);
        let compile_flags: Vec<&str> = optimisation.iter().chain(sanitize.iter()).copied().collect();
        let (shard_objects, object_hits, object_misses) =
            profile::time("object_compile", || objects::compile_all(&modules, &compile_flags, &cache))?;
        profile::metric("object_hits", object_hits as i64);
        profile::metric("object_misses", object_misses as i64);
        let mut clang = Command::new("clang");
        clang
            .args(optimisation)
            .arg("-Wno-override-module")
            .args(sanitize)
            .args(&shard_objects)
            .args(&runtime)
            .args(ray_runtime::LIBRARIES);
        add_links(&mut clang, &links);
        profile::time("clang", || clang.arg("-o").arg(output).output())
            .map_err(|e| format!("could not run clang (is it installed?): {e}"))?
    } else {
        let ir = profile::time("codegen", || ray_codegen::emit_with_cost(&program, entry, &location, debugging, cost));
        profile::metric("shards", 1);
        profile::metric("ir_bytes", ir.len() as i64);
        let source = output.with_extension("ll");
        let io = |e: std::io::Error| format!("{}: {e}", source.display());
        profile::time("write_ir", || std::fs::write(&source, ir)).map_err(io)?;
        let mut clang = Command::new("clang");
        clang
            .args(optimisation)
            .arg("-Wno-override-module")
            .args(sanitize)
            .arg(&source)
            .args(["-x", "none"])
            .args(&runtime)
            .args(ray_runtime::LIBRARIES);
        add_links(&mut clang, &links);
        let result = profile::time("clang", || clang.arg("-o").arg(output).output())
            .map_err(|e| format!("could not run clang (is it installed?): {e}"))?;
        if !result.status.success() {
            return Err(format!(
                "clang rejected the generated code; this is a Rayline bug ({}):\n{}",
                source.display(),
                String::from_utf8_lossy(&result.stderr)
            ));
        }
        result
    };
    if !result.status.success() {
        return Err(format!(
            "clang rejected the generated code; this is a Rayline bug ({}):\n{}",
            output.display(),
            String::from_utf8_lossy(&result.stderr)
        ));
    }
    profile::time("artifact_store", || artifact::store(target, &key, output));
    Ok(true)
}

fn add_links(clang: &mut Command, links: &[String]) {
    for library in links {
        if library.contains('/') || library.ends_with(".a") || library.ends_with(".so") {
            clang.arg(library);
            if let Some(parent) = Path::new(library).parent().filter(|p| !p.as_os_str().is_empty()) {
                clang.arg(format!("-Wl,-rpath,{}", parent.display()));
            }
        } else {
            clang.arg(format!("-l{library}"));
        }
    }
}
