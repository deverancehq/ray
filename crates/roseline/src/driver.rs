//! Checked program to native binary through clang.
use crate::frontend::{self, Target};
use rose_codegen::Entry;
use rose_source::render_human;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy)]
pub enum Profile {
    Debug,
    Release,
}

/// Compiles `target` into `output`. Prints diagnostics and returns `false` on errors.
pub fn compile(target: &Target, entry: Entry, profile: Profile, output: &Path) -> Result<bool, String> {
    let (program, diagnostics) = frontend::check(&target.loaded);
    let Some(program) = program else {
        eprint!("{}", render_human(&target.loaded.map, &diagnostics));
        eprintln!("{} errores", diagnostics.len());
        return Ok(false);
    };
    if entry == Entry::Main && program.main.is_none() {
        return Err("no hay `function main()` en src/main.rose".into());
    }
    let map = &target.loaded.map;
    let location = |span: rose_source::Span| {
        let (line, _) = map.position(span);
        format!("{}:{line}", map.file(span.file).path.display())
    };
    let ir = rose_codegen::emit(&program, entry, &location);

    let cache = cache_directory()?;
    let optimisation = match profile {
        Profile::Debug => "-O0",
        Profile::Release => "-O3",
    };
    // For Roseline's own tests: catches memory errors in generated programs.
    let sanitize: &[&str] = match std::env::var_os("ROSELINE_SANITIZE") {
        Some(_) => &["-fsanitize=address", "-g"],
        None => &[],
    };
    let runtime = rose_runtime::objects(&cache, &[&["-O2"], sanitize].concat())?;
    let source = output.with_extension("ll");
    let io = |e: std::io::Error| format!("{}: {e}", source.display());
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    std::fs::write(&source, ir).map_err(io)?;
    let result = Command::new("clang")
        .args([optimisation, "-Wno-override-module"])
        .args(sanitize)
        .arg(&source)
        .args(["-x", "none"])
        .args(&runtime)
        .args(rose_runtime::LIBRARIES)
        .arg("-o")
        .arg(output)
        .output()
        .map_err(|e| format!("no se pudo ejecutar clang (¿está instalado?): {e}"))?;
    if !result.status.success() {
        return Err(format!(
            "clang rechazó el código generado; es un fallo de Roseline ({}):\n{}",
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
    let home = std::env::var_os("HOME").ok_or("HOME no está definido; define ROSELINE_CACHE")?;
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
