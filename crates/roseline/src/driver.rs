//! Checked program to native binary through clang.
use crate::frontend::{self, Target};
use rose_codegen::Entry;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy)]
pub enum Profile {
    Debug,
    Release,
}

/// Compiles `target` into `output`. Prints diagnostics and returns `false` on errors.
/// `only` keeps the one test with that name.
pub fn compile(target: &Target, entry: Entry, profile: Profile, output: &Path, only: Option<&str>) -> Result<bool, String> {
    let (program, diagnostics) = frontend::check(&target.loaded);
    let Some(mut program) = program else {
        frontend::report(&target.loaded.map, &diagnostics);
        return Ok(false);
    };
    if entry == Entry::Main && program.main.is_none() {
        return Err("there is no `function main()` in source/main.rose".into());
    }
    if let Some(name) = only {
        program.tests.retain(|t| t.name == name);
        if program.tests.is_empty() {
            return Err(format!("there is no test \"{name}\""));
        }
    }
    let map = &target.loaded.map;
    let location = |span: rose_source::Span| {
        let (line, _) = map.position(span);
        format!("{}:{line}", map.file(span.file).path.display())
    };
    // Debug builds can be stepped through with `gdb` or `lldb`.
    let position = |span: rose_source::Span| {
        let (line, column) = map.position(span);
        (map.file(span.file).path.display().to_string(), line as u32, column as u32)
    };
    let debugging = matches!(profile, Profile::Debug).then_some(&position as rose_codegen::Position);
    let ir = rose_codegen::emit(&program, entry, &location, debugging);

    let cache = cache_directory()?;
    // Release builds optimise across the program and the runtime at once, so
    // that list, map and counter operations are inlined into Rose code.
    let (optimisation, runtime_flags): (&[&str], &[&str]) = match profile {
        Profile::Debug => (&["-O0"], &["-O2"]),
        Profile::Release => (&["-O3", "-flto"], &["-O3", "-flto"]),
    };
    // For Roseline's own tests: catches memory errors in generated programs.
    let sanitize: &[&str] = match std::env::var_os("ROSELINE_SANITIZE") {
        Some(_) => &["-fsanitize=address", "-g"],
        None => &[],
    };
    let runtime = rose_runtime::objects(&cache, &[runtime_flags, sanitize].concat())?;
    let source = output.with_extension("ll");
    let io = |e: std::io::Error| format!("{}: {e}", source.display());
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    std::fs::write(&source, ir).map_err(io)?;
    let result = Command::new("clang")
        .args(optimisation)
        .arg("-Wno-override-module")
        .args(sanitize)
        .arg(&source)
        .args(["-x", "none"])
        .args(&runtime)
        .args(rose_runtime::LIBRARIES)
        .arg("-o")
        .arg(output)
        .output()
        .map_err(|e| format!("could not run clang (is it installed?): {e}"))?;
    if !result.status.success() {
        return Err(format!(
            "clang rejected the generated code; this is a Roseline bug ({}):\n{}",
            source.display(),
            String::from_utf8_lossy(&result.stderr)
        ));
    }
    Ok(true)
}

fn cache_directory() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("ROSELINE_CACHE") {
        return Ok(dir.into());
    }
    let home = std::env::var_os("HOME").ok_or("HOME is not set; set ROSELINE_CACHE")?;
    Ok(PathBuf::from(home).join(".cache/roseline"))
}

pub fn output_path(target: &Target, kind: &str) -> PathBuf {
    target.root.join("target/rose").join(kind).join(&target.name)
}

/// Runs a built binary and forwards its exit status.
pub fn execute(binary: &Path, args: &[String]) -> Result<std::process::ExitCode, String> {
    let binary = binary.canonicalize().map_err(|e| format!("{}: {e}", binary.display()))?;
    let status = Command::new(&binary).args(args).status().map_err(|e| format!("{}: {e}", binary.display()))?;
    let code = status.code().unwrap_or(134);
    Ok(std::process::ExitCode::from(code as u8))
}
