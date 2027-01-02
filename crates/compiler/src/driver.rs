//! Checked program to native binary through clang.
use crate::artifact;
use crate::frontend::{self, Prepared, Target};
use crate::objects;
use crate::profile;
use ray_codegen::Entry;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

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
        Profile::Release => (&["-O1"], &["-O3"]),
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

/// Returns true when a verified cached binary was restored from a pre-parse fingerprint.
pub fn restore_prepared(
    prepared: &Prepared,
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
    let key = profile::time("artifact_key", || artifact::key_for(&prepared.name, &prepared.fingerprint, &recipe));
    let hit = profile::time("artifact_lookup", || artifact::restore_at(&prepared.root, &key, output));
    profile::metric("artifact_hit", hit as i64);
    Ok(hit)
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
    let (optimisation, runtime_flags) = profile_flags(profile);
    let sanitize = sanitize_flags();
    let shard_size: usize = std::env::var("RAYLINE_SHARD_SIZE").ok().and_then(|v| v.parse().ok()).unwrap_or(64);
    let request = crate::manifest::Request {
        recipe: &recipe,
        entry,
        profile,
        output,
        only,
        cost,
        key: &key,
        optimisation,
        runtime_flags,
        sanitize,
        shard_size,
    };
    if profile::time("manifest", || crate::manifest::try_incremental(target, &request))? {
        return Ok(true);
    }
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
    let cache = ray_project::cache_directory()?;
    add_shims(&mut program, &cache)?;
    let links = program.links.clone();
    let reachable = ray_codegen::reachable_functions(&program, entry);
    profile::metric("program_functions", program.functions.len() as i64);
    profile::metric("functions", reachable.len() as i64);
    let sharded = std::env::var_os("RAYLINE_NO_CACHE").is_none() && shard_size > 0 && reachable.len() > shard_size;
    let runtime = profile::time("runtime", || ray_runtime::objects(&cache, &[runtime_flags, sanitize].concat()))?;
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", output.display()))?;
    }
    if sharded {
        let hashes = profile::time("hashes", || ray_project::module_hashes(&target.root, &target.loaded));
        let keys = profile::time("shard_keys", || {
            crate::shards::Keys::new(
                &program,
                entry,
                target,
                &hashes,
                &reachable,
                debugging.is_some(),
                cost,
                optimisation,
                sanitize,
            )
        })?;
        let groups: Vec<Vec<usize>> = profile::time("shard_groups", || {
            crate::manifest::shard_groups(&target.loaded, &program, &reachable, shard_size)
        });
        let mut keys_by_slot: Vec<String> = groups.iter().map(|group| keys.shard(&program, group.as_slice())).collect();
        keys_by_slot.push(keys.glue());
        let glue_slot = groups.len();
        let mut objects_by_slot: Vec<Option<std::path::PathBuf>> = vec![None; keys_by_slot.len()];
        let mut misses: Vec<(usize, String)> = Vec::new();
        let mut shard_hits = 0usize;
        for (slot, key) in keys_by_slot.iter().enumerate() {
            if let Some(object) = objects::cached_shard(key, &cache) {
                objects_by_slot[slot] = Some(object);
                shard_hits += 1;
            } else {
                misses.push((slot, key.clone()));
            }
        }
        let shard_misses = misses.len();
        let emit_one = |slot: usize| {
            if slot == glue_slot {
                ray_codegen::emit_glue(&program, entry, &location, debugging, cost, &reachable)
            } else {
                ray_codegen::emit_shard(&program, entry, &location, debugging, cost, &reachable, &groups[slot])
            }
        };
        let mut emitted: Vec<(usize, String)> = Vec::with_capacity(shard_misses);
        if shard_misses > 1 {
            let next = AtomicUsize::new(0);
            let done = Mutex::new(Vec::with_capacity(shard_misses));
            let workers = ray_runtime::jobs(shard_misses);
            profile::time("codegen", || {
                std::thread::scope(|scope| {
                    for _ in 0..workers {
                        scope.spawn(|| loop {
                            let index = next.fetch_add(1, Ordering::Relaxed);
                            if index >= misses.len() {
                                break;
                            }
                            let ir = emit_one(misses[index].0);
                            if let Ok(mut done) = done.lock() {
                                done.push((index, ir));
                            }
                        });
                    }
                });
            });
            emitted = done.into_inner().map_err(|_| "codegen lock poisoned".to_string())?;
            emitted.sort_by_key(|entry| entry.0);
        } else if let Some((slot, _)) = misses.first() {
            let ir = profile::time("codegen", || emit_one(*slot));
            emitted.push((0, ir));
        }
        let mut irs: Vec<String> = Vec::with_capacity(shard_misses);
        let mut miss_slots: Vec<usize> = Vec::with_capacity(shard_misses);
        let mut miss_keys: Vec<String> = Vec::with_capacity(shard_misses);
        let mut emitted_bytes = 0usize;
        for (ir, (slot, key)) in emitted.into_iter().map(|(_, ir)| ir).zip(misses) {
            emitted_bytes += ir.len();
            irs.push(ir);
            miss_slots.push(slot);
            miss_keys.push(key);
        }
        debug_assert_eq!(irs.len(), shard_misses);
        profile::metric("shards", keys_by_slot.len() as i64);
        profile::metric("shard_hits", shard_hits as i64);
        profile::metric("shard_misses", shard_misses as i64);
        profile::metric("ir_bytes", emitted_bytes as i64);
        let compile_flags: Vec<&str> = optimisation.iter().chain(sanitize.iter()).copied().collect();
        let (compiled, internal_hits, internal_misses) =
            profile::time("object_compile", || objects::compile_all_keyed(&irs, &compile_flags, &cache))?;
        for ((path, _hit, ir_key), (slot, shard_key)) in compiled.into_iter().zip(miss_slots.into_iter().zip(miss_keys))
        {
            let _ = objects::store_shard(&shard_key, &ir_key, &cache);
            objects_by_slot[slot] = Some(path);
        }
        let shard_objects: Vec<std::path::PathBuf> =
            objects_by_slot.into_iter().map(|object| object.expect("every shard compiled or cached")).collect();
        profile::metric("object_hits", (shard_hits + internal_hits) as i64);
        profile::metric("object_misses", internal_misses as i64);
        let mut clang = ray_runtime::linker();
        clang
            .args(optimisation)
            .arg("-Wno-override-module")
            .args(sanitize)
            .args(&shard_objects)
            .args(&runtime)
            .args(ray_runtime::LIBRARIES);
        add_links(&mut clang, &links);
        let result = profile::time("clang", || clang.arg("-o").arg(output).output())
            .map_err(|e| format!("could not run clang (is it installed?): {e}"))?;
        if result.status.success() && only.is_none() {
            crate::manifest::save_from_build(
                &target.root,
                &recipe,
                shard_size,
                target,
                &program,
                &hashes,
                keys.meta(),
                &reachable,
                &groups,
            );
        }
        if !result.status.success() {
            return Err(link_failure(output, &result.stderr));
        }
    } else {
        let ir = profile::time("codegen", || ray_codegen::emit_with_cost(&program, entry, &location, debugging, cost));
        profile::metric("shards", 1);
        profile::metric("ir_bytes", ir.len() as i64);
        link_module(ir, &[optimisation, sanitize].concat(), &runtime, &links, output)?;
    }
    profile::time("artifact_store", || artifact::store(target, &key, output));
    Ok(true)
}

/// Links one module of IR with the runtime.
fn link_module(
    ir: String,
    flags: &[&str],
    runtime: &[std::path::PathBuf],
    links: &[String],
    output: &Path,
) -> Result<(), String> {
    let source = output.with_extension("ll");
    let io = |e: std::io::Error| format!("{}: {e}", source.display());
    profile::time("write_ir", || std::fs::write(&source, ir)).map_err(io)?;
    let mut clang = ray_runtime::linker();
    clang
        .args(flags)
        .arg("-Wno-override-module")
        .arg(&source)
        .args(["-x", "none"])
        .args(runtime)
        .args(ray_runtime::LIBRARIES);
    add_links(&mut clang, links);
    let result = profile::time("clang", || clang.arg("-o").arg(output).output())
        .map_err(|e| format!("could not run clang (is it installed?): {e}"))?;
    if !result.status.success() {
        return Err(link_failure(&source, &result.stderr));
    }
    Ok(())
}

/// A build that observes the program; it is whole and never cached.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Instrument {
    /// Tests that record which lines of the project ran.
    Coverage,
    /// The optimised program with the lines of its source.
    Profile,
}

/// Builds `output`, and gives the name and file of each function `ray.N` of it.
/// `None` after printing diagnostics.
pub fn compile_instrumented(
    target: &Target,
    instrument: Instrument,
    output: &Path,
) -> Result<Option<Vec<(String, String)>>, String> {
    let (entry, profile) = match instrument {
        Instrument::Coverage => (Entry::Tests, Profile::Debug),
        Instrument::Profile => (Entry::Main, Profile::Release),
    };
    let (program, diagnostics) = frontend::check(&target.loaded);
    let Some(program) = program else {
        frontend::report(&target.loaded.map, &diagnostics);
        return Ok(None);
    };
    if entry == Entry::Main && program.main.is_none() {
        return Err("there is no `function main()` in source/main.ray".into());
    }
    let map = &target.loaded.map;
    let path = |span: ray_source::Span| map.file(span.file).path.display().to_string();
    let location = |span: ray_source::Span| format!("{}:{}", path(span), map.position(span).0);
    let position = |span: ray_source::Span| {
        let (line, column) = map.position(span);
        (path(span), line as u32, column as u32)
    };
    // The project's own code, without its tests and benchmarks.
    let input = &target.loaded.input;
    let own: std::collections::HashSet<u32> = input
        .modules
        .iter()
        .filter(|m| input.packages[m.package].tests)
        .filter(|m| !m.path.last().is_some_and(|name| name.ends_with(".test") || name.ends_with(".bench")))
        .map(|m| m.file)
        .collect();
    let counted = |span: ray_source::Span| own.contains(&span.file).then(|| (path(span), map.position(span).0 as u32));
    let coverage = instrument == Instrument::Coverage;
    let extra: Vec<usize> = if coverage {
        (0..program.functions.len())
            .filter(|&index| {
                let span = program.functions[index].span;
                span != ray_source::Span::default()
                    && own.contains(&span.file)
                    && !program.tests.iter().any(|test| test.function == index)
            })
            .collect()
    } else {
        Vec::new()
    };
    let cover = coverage.then_some(&counted as ray_codegen::Cover);
    let ir = profile::time("codegen", || {
        ray_codegen::emit_instrumented(&program, entry, &location, &position, &extra, cover)
    });
    let (optimisation, runtime_flags) = profile_flags(profile);
    let sanitize = sanitize_flags();
    let cache = ray_project::cache_directory()?;
    let runtime = profile::time("runtime", || ray_runtime::objects(&cache, &[runtime_flags, sanitize].concat()))?;
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", output.display()))?;
    }
    link_module(ir, &[optimisation, sanitize].concat(), &runtime, &program.links, output)?;
    Ok(Some(program.functions.iter().map(|f| (f.name.clone(), path(f.span))).collect()))
}

/// Writes the C functions the foreign boundary needs, for `clang` to build with
/// the program, under a name that changes with them.
fn add_shims(program: &mut ray_hir::Program, cache: &Path) -> Result<(), String> {
    if program.shims.is_empty() {
        return Ok(());
    }
    let mut source = String::from("#include <stdint.h>\n");
    source.extend(program.shims.values().map(String::as_str));
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash(&source, &mut hash);
    let path = cache.join(format!("shims-{:016x}.c", std::hash::Hasher::finish(&hash)));
    std::fs::create_dir_all(cache)
        .and_then(|()| std::fs::write(&path, source))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    program.links.push(path.to_string_lossy().into_owned());
    Ok(())
}

/// A library the program asks for and the system lacks is not a bug of ours.
pub(crate) fn link_failure(built: &Path, stderr: &[u8]) -> String {
    let stderr = String::from_utf8_lossy(stderr);
    // GNU ld, then lld.
    let missing = ["cannot find -l", "unable to find library -l"].iter().find_map(|marker| {
        let (_, rest) = stderr.split_once(marker)?;
        rest.split([':', '\n', ' ']).next()
    });
    match missing {
        Some(library) => format!(
            "the C library `{library}` is not installed, or `from \"{library}\"` names it wrong: install its \
             development package, or write its name without `lib` and `.so`"
        ),
        None => format!("clang rejected the generated code; this is a Rayline bug ({}):\n{stderr}", built.display()),
    }
}

fn add_links(clang: &mut Command, links: &[String]) {
    for library in links {
        if library.contains('/') || library.ends_with(".a") || library.ends_with(".so") {
            clang.arg(library);
            if let Some(parent) =
                Path::new(library).parent().filter(|p| !p.as_os_str().is_empty() && !library.ends_with(".c"))
            {
                clang.arg(format!("-Wl,-rpath,{}", parent.display()));
            }
        } else {
            clang.arg(format!("-l{library}"));
        }
    }
}
