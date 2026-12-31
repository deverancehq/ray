//! Content-addressed object cache for function shards.
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

const VERSION: &[u8] = b"rayline-shard-object-v1";

fn hash_hex(hash: Sha256) -> String {
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn digest(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let mut hash = Sha256::new();
    hash.update(bytes);
    Some(hash_hex(hash))
}

fn key(ir: &str, flags: &[&str]) -> Result<String, String> {
    let mut hash = Sha256::new();
    hash.update(VERSION);
    hash.update(std::env::consts::OS.as_bytes());
    hash.update(std::env::consts::ARCH.as_bytes());
    hash.update(ray_runtime::clang_identity()?.as_bytes());
    for flag in flags {
        hash.update((flag.len() as u64).to_le_bytes());
        hash.update(flag.as_bytes());
    }
    hash.update((ir.len() as u64).to_le_bytes());
    hash.update(ir.as_bytes());
    Ok(hash_hex(hash))
}

static TEMP: AtomicUsize = AtomicUsize::new(0);

/// Returns a cached `.o` for this shard or compiles it with clang.
pub fn compile(ir: &str, flags: &[&str], cache: &Path) -> Result<(PathBuf, bool), String> {
    let key = key(ir, flags)?;
    let directory = cache.join("objects");
    let object = directory.join(format!("{key}.o"));
    let receipt = directory.join(format!("{key}.sha256"));
    let valid = std::fs::read_to_string(&receipt).ok().is_some_and(|expected| {
        std::fs::metadata(&object).is_ok_and(|m| m.is_file() && m.len() > 0)
            && digest(&object).as_deref() == Some(expected.trim())
    });
    if valid {
        return Ok((object, true));
    }
    std::fs::create_dir_all(&directory).map_err(|e| format!("could not create {}: {e}", directory.display()))?;
    let temp = TEMP.fetch_add(1, Ordering::Relaxed);
    let suffix = format!("{}.{temp}", std::process::id());
    let source = directory.join(format!("{key}.{suffix}.ll"));
    let partial = directory.join(format!("{key}.{suffix}.o"));
    std::fs::write(&source, ir).map_err(|e| format!("{}: {e}", source.display()))?;
    let output = Command::new("clang")
        .args(flags)
        .arg("-Wno-override-module")
        .arg("-c")
        .arg(&source)
        .arg("-o")
        .arg(&partial)
        .output()
        .map_err(|e| format!("could not run clang (is it installed?): {e}"))?;
    let _ = std::fs::remove_file(&source);
    if !output.status.success() {
        let _ = std::fs::remove_file(&partial);
        return Err(format!(
            "clang rejected a shard of generated code; this is a Rayline bug:\n{}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    if let Err(error) = std::fs::rename(&partial, &object) {
        let _ = std::fs::remove_file(&partial);
        return Err(format!("{}: {error}", object.display()));
    }
    if let Some(checksum) = digest(&object) {
        let receipt_tmp = directory.join(format!("{key}.sha256.{suffix}"));
        if std::fs::write(&receipt_tmp, format!("{checksum}\n")).is_ok() {
            let _ = std::fs::rename(&receipt_tmp, &receipt);
        }
    }
    Ok((object, false))
}

/// Compiles shards in parallel, returning objects in their original order.
pub fn compile_all(irs: &[String], flags: &[&str], cache: &Path) -> Result<(Vec<PathBuf>, usize, usize), String> {
    let next = AtomicUsize::new(0);
    let failure = Mutex::new(None::<String>);
    let results: Mutex<Vec<(usize, PathBuf, bool)>> = Mutex::new(Vec::with_capacity(irs.len()));
    let workers = ray_runtime::jobs(irs.len());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                if failure.lock().is_ok_and(|f| f.is_some()) {
                    break;
                }
                let index = next.fetch_add(1, Ordering::Relaxed);
                if index >= irs.len() {
                    break;
                }
                match compile(&irs[index], flags, cache) {
                    Ok((path, hit)) => {
                        if let Ok(mut done) = results.lock() {
                            done.push((index, path, hit));
                        }
                    }
                    Err(message) => {
                        if let Ok(mut slot) = failure.lock() {
                            if slot.is_none() {
                                *slot = Some(message);
                            }
                        }
                    }
                }
            });
        }
    });
    if let Some(message) = failure.into_inner().ok().flatten() {
        return Err(message);
    }
    let mut done = results.into_inner().map_err(|_| "object cache lock poisoned".to_string())?;
    done.sort_by_key(|entry| entry.0);
    let hits = done.iter().filter(|entry| entry.2).count();
    let misses = done.len() - hits;
    Ok((done.into_iter().map(|entry| entry.1).collect(), hits, misses))
}
