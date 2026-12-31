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

fn valid_object(directory: &Path, key: &str) -> Option<PathBuf> {
    let object = directory.join(format!("{key}.o"));
    let receipt = directory.join(format!("{key}.sha256"));
    let expected = std::fs::read_to_string(receipt).ok()?;
    let metadata = std::fs::metadata(&object).ok()?;
    if !metadata.is_file() || metadata.len() == 0 {
        return None;
    }
    if digest(&object).as_deref() != Some(expected.trim()) {
        return None;
    }
    Some(object)
}

fn write_receipt(directory: &Path, key: &str, object: &Path, suffix: &str) {
    if let Some(checksum) = digest(object) {
        let receipt = directory.join(format!("{key}.sha256"));
        let receipt_tmp = directory.join(format!("{key}.sha256.{suffix}"));
        if std::fs::write(&receipt_tmp, format!("{checksum}\n")).is_ok() {
            let _ = std::fs::rename(&receipt_tmp, &receipt);
        }
    }
}

fn compile_error(stderr: &[u8]) -> String {
    format!("clang rejected a shard of generated code; this is a Rayline bug:\n{}", String::from_utf8_lossy(stderr))
}

/// Cached object for a shard IR key, without reading or hashing the IR again.
pub fn cached_shard(shard_key: &str, cache: &Path) -> Option<PathBuf> {
    let mapping = cache.join("shards").join(format!("{shard_key}.ir"));
    let ir_key = std::fs::read_to_string(mapping).ok()?;
    let ir_key = ir_key.trim();
    if ir_key.len() != 64 || !ir_key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    valid_object(&cache.join("objects"), ir_key)
}

/// Records which object corresponds to a shard IR key.
pub fn store_shard(shard_key: &str, ir_key: &str, cache: &Path) -> Result<(), String> {
    let directory = cache.join("shards");
    std::fs::create_dir_all(&directory).map_err(|e| format!("could not create {}: {e}", directory.display()))?;
    let temp = TEMP.fetch_add(1, Ordering::Relaxed);
    let suffix = format!("{}.{temp}", std::process::id());
    let final_path = directory.join(format!("{shard_key}.ir"));
    let partial = directory.join(format!("{shard_key}.ir.{suffix}"));
    std::fs::write(&partial, format!("{ir_key}\n")).map_err(|e| format!("{}: {e}", partial.display()))?;
    if let Err(error) = std::fs::rename(&partial, &final_path) {
        let _ = std::fs::remove_file(&partial);
        return Err(format!("{}: {error}", final_path.display()));
    }
    Ok(())
}

type Compiled = (PathBuf, bool, String);

/// Compiles shards in parallel, batching clang invocations on cold caches.
pub fn compile_all_keyed(
    irs: &[String],
    flags: &[&str],
    cache: &Path,
) -> Result<(Vec<Compiled>, usize, usize), String> {
    if irs.is_empty() {
        return Ok((Vec::new(), 0, 0));
    }
    let directory = cache.join("objects");
    let workers = ray_runtime::jobs(irs.len());
    let next = AtomicUsize::new(0);
    let failure = Mutex::new(None::<String>);
    let keyed: Mutex<Vec<(usize, String, Option<PathBuf>)>> = Mutex::new(Vec::with_capacity(irs.len()));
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
                match key(&irs[index], flags) {
                    Ok(key) => {
                        let found = valid_object(&directory, &key);
                        if let Ok(mut done) = keyed.lock() {
                            done.push((index, key, found));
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
    let mut keyed = keyed.into_inner().map_err(|_| "object cache lock poisoned".to_string())?;
    keyed.sort_by_key(|entry| entry.0);
    let hits = keyed.iter().filter(|entry| entry.2.is_some()).count();
    let pending: Vec<(usize, String)> =
        keyed.iter().filter(|entry| entry.2.is_none()).map(|entry| (entry.0, entry.1.clone())).collect();
    let misses = pending.len();
    let mut by_index: Vec<Option<Compiled>> = vec![None; irs.len()];
    if misses == 0 {
        for (index, key, object) in keyed {
            by_index[index] = Some((object.expect("hit has an object"), true, key));
        }
        return Ok((by_index.into_iter().map(|entry| entry.expect("every shard cached")).collect(), hits, 0));
    }
    std::fs::create_dir_all(&directory).map_err(|e| format!("could not create {}: {e}", directory.display()))?;
    let batches: Vec<Vec<(usize, String)>> = pending.into_iter().map(|item| vec![item]).collect();
    let batch_next = AtomicUsize::new(0);
    let compiled: Mutex<Vec<(usize, String, PathBuf)>> = Mutex::new(Vec::with_capacity(misses));
    let compile_failure = Mutex::new(None::<String>);
    std::thread::scope(|scope| {
        for _ in 0..workers.min(batches.len()) {
            scope.spawn(|| loop {
                if compile_failure.lock().is_ok_and(|f| f.is_some()) {
                    break;
                }
                let batch_index = batch_next.fetch_add(1, Ordering::Relaxed);
                let Some(batch) = batches.get(batch_index) else { break };
                let temp = TEMP.fetch_add(1, Ordering::Relaxed);
                let suffix = format!("{}.{}", std::process::id(), temp);
                let mut names = Vec::with_capacity(batch.len());
                let mut cleanup = Vec::with_capacity(batch.len() * 2);
                let mut write_error = None;
                for (slot, (index, key)) in batch.iter().enumerate() {
                    let name = format!("{key}.{suffix}.{slot}");
                    let source = directory.join(format!("{name}.ll"));
                    if let Err(error) = std::fs::write(&source, &irs[*index]) {
                        write_error = Some(format!("{}: {error}", source.display()));
                        break;
                    }
                    cleanup.push(source);
                    cleanup.push(directory.join(format!("{name}.o")));
                    names.push(format!("{name}.ll"));
                }
                if let Some(message) = write_error {
                    for path in &cleanup {
                        let _ = std::fs::remove_file(path);
                    }
                    if let Ok(mut slot) = compile_failure.lock() {
                        *slot = Some(message);
                    }
                    break;
                }
                let output = Command::new("clang")
                    .args(flags)
                    .arg("-Wno-override-module")
                    .arg("-c")
                    .args(&names)
                    .current_dir(&directory)
                    .output();
                let result = match output {
                    Ok(out) if out.status.success() => {
                        let mut paths = Vec::with_capacity(batch.len());
                        let mut ok = true;
                        for (slot, (index, key)) in batch.iter().enumerate() {
                            let partial = directory.join(format!("{key}.{suffix}.{slot}.o"));
                            let object = directory.join(format!("{key}.o"));
                            if let Err(error) = std::fs::rename(&partial, &object) {
                                if let Ok(mut slot) = compile_failure.lock() {
                                    *slot = Some(format!("{}: {error}", object.display()));
                                }
                                ok = false;
                                break;
                            }
                            write_receipt(&directory, key, &object, &suffix);
                            paths.push((*index, key.clone(), object));
                        }
                        if ok {
                            if let Ok(mut done) = compiled.lock() {
                                done.extend(paths);
                            }
                            Ok(())
                        } else {
                            Err(String::new())
                        }
                    }
                    Ok(out) => Err(compile_error(&out.stderr)),
                    Err(error) => Err(format!("could not run clang (is it installed?): {error}")),
                };
                for path in &cleanup {
                    let _ = std::fs::remove_file(path);
                }
                if let Err(message) = result {
                    if !message.is_empty() {
                        if let Ok(mut slot) = compile_failure.lock() {
                            if slot.is_none() {
                                *slot = Some(message);
                            }
                        }
                    }
                }
            });
        }
    });
    if let Some(message) = compile_failure.into_inner().ok().flatten() {
        return Err(message);
    }
    let mut compiled = compiled.into_inner().map_err(|_| "object cache lock poisoned".to_string())?;
    compiled.sort_by_key(|entry| entry.0);
    for (index, key, object) in compiled {
        by_index[index] = Some((object, false, key));
    }
    for (index, key, object) in keyed {
        if let Some(object) = object {
            by_index[index] = Some((object, true, key));
        }
    }
    Ok((by_index.into_iter().map(|entry| entry.expect("every shard compiled or cached")).collect(), hits, misses))
}
