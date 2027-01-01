//! `rayline profile`: where the optimised program spends its CPU time, sampled
//! by Linux `perf` and told in Ray's functions and lines.
use ray_compiler::{compile_instrumented, open, Instrument};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Output};

/// Samples a second; a prime, so as not to move in step with the program.
const FREQUENCY: u32 = 997;
/// The most functions, lines and runtime symbols listed.
const LISTED: usize = 30;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let split = args.iter().position(|a| a == "--");
    let (own, program) = match split {
        Some(at) => (&args[..at], &args[at + 1..]),
        None => (args, &args[..0]),
    };
    let (json, own) = super::take_json(own);
    let file = super::file_argument(&own)?;
    let target = open(file.as_deref())?;
    let binary = super::output_path(&target, "profile");
    let data = binary.with_extension("perf.data");

    let (checked, diagnostics) = ray_compiler::check_with(&target.loaded, false);
    if checked.is_none() || super::has_errors(&diagnostics) {
        if json {
            super::emit_json(json!({
                "ok": false,
                "diagnostics": super::diagnostics_json(&target.loaded.map, &diagnostics),
            }));
        } else {
            ray_compiler::report(&target.loaded.map, &diagnostics);
        }
        return Ok(ExitCode::FAILURE);
    }
    drop(checked);
    let Some(names) = compile_instrumented(&target, Instrument::Profile, &binary)? else {
        return Ok(ExitCode::FAILURE);
    };
    probe(&data)?;

    let binary = binary.canonicalize().map_err(|e| format!("{}: {e}", binary.display()))?;
    let mut record = record(&data);
    record.arg(&binary).args(program);
    let (status, stdout, stderr) = if json {
        let out = record.output().map_err(|e| format!("could not run perf: {e}"))?;
        (out.status, out.stdout, out.stderr)
    } else {
        (record.status().map_err(|e| format!("could not run perf: {e}"))?, Vec::new(), Vec::new())
    };
    let script = perf()
        .args(["script", "--inline", "--full-source-path", "-F", "ip,sym,dso,srcline", "-i"])
        .arg(&data)
        .output()
        .map_err(|e| format!("could not run perf: {e}"))?;
    if !script.status.success() {
        return Err(format!("perf could not read the samples: {}", last_lines(&script)));
    }
    let profile = Profile::read(&String::from_utf8_lossy(&script.stdout), &binary, &names);
    let mut report = profile.report();
    report["data"] = json!(data.display().to_string());

    let code = status.code().unwrap_or(134);
    if json {
        super::emit_json(json!({
            "ok": status.success(),
            "diagnostics": [],
            "profile": report,
            "exitCode": code,
            "stdout": String::from_utf8_lossy(&stdout),
            "stderr": String::from_utf8_lossy(&stderr),
        }));
    } else {
        print(&report);
    }
    Ok(ExitCode::from(code as u8))
}

fn perf() -> Command {
    let mut command = Command::new("perf");
    // Looking symbols up must not go to the network.
    command.env("DEBUGINFOD_URLS", "");
    command
}

/// `perf record` of user code alone, which `perf_event_paranoid` 2 allows.
fn record(data: &Path) -> Command {
    let mut command = perf();
    command
        .args(["record", "-q", "-N", "-e", "task-clock:u", "--user-callchains", "--call-graph", "dwarf"])
        .args(["-F", &FREQUENCY.to_string(), "-o"])
        .arg(data)
        .arg("--");
    command
}

/// Fails with the reason when this machine does not let `perf` sample, before
/// the program runs.
fn probe(data: &Path) -> Result<(), String> {
    let needs = "`rayline profile` needs Linux `perf`";
    let tried = record(data)
        .arg("true")
        .output()
        .map_err(|e| format!("{needs}, which could not be run ({e}): install the `perf` (or `linux-tools`) package"))?;
    if tried.status.success() {
        return Ok(());
    }
    Err(format!(
        "{needs}, which cannot sample here; `kernel.perf_event_paranoid` must be 2 or less, and containers often \
         forbid it. perf says:\n{}",
        last_lines(&tried)
    ))
}

fn last_lines(output: &Output) -> String {
    let text = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(6)..].join("\n")
}

/// A Ray frame of one sample.
struct Frame {
    function: String,
    /// Where it is declared; empty for an inlined call perf gives no line of.
    file: String,
    /// The line it is at, when perf knows it.
    line: Option<u32>,
}

#[derive(Default)]
struct Profile {
    samples: u64,
    /// By function and file: as the innermost Ray frame, and anywhere.
    functions: HashMap<(String, String), (u64, u64)>,
    lines: HashMap<(String, u32, String), u64>,
    /// Time in the C runtime and libraries, under whatever Ray called them.
    runtime: HashMap<String, u64>,
}

/// `path:line`, with ` (inlined)` after it for an inlined call.
fn place(line: &str) -> Option<(String, u32)> {
    let line = line.trim().trim_end_matches(" (inlined)");
    let (path, number) = line.rsplit_once(':')?;
    let number = number.parse().ok().filter(|&n| n > 0)?;
    path.ends_with(".ray").then(|| (shown(path), number))
}

/// Relative to where the command runs, as other messages are.
fn shown(path: &str) -> String {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::new());
    Path::new(path).strip_prefix(cwd).map_or_else(|_| path.to_string(), |p| p.display().to_string())
}

impl Profile {
    /// Reads the samples of `perf script`: a line for each frame, innermost
    /// first, its source line under it, and an empty line after each sample.
    fn read(script: &str, binary: &Path, names: &[(String, String)]) -> Self {
        let ours = format!(" ({})", binary.display());
        let mut profile = Profile::default();
        let mut frames: Vec<Frame> = Vec::new();
        let mut leaf: Option<String> = None;
        // Whether the line before was a Ray frame, whose place comes next.
        let mut placing = false;
        for line in script.lines().chain([""]) {
            if line.trim().is_empty() {
                if let Some(leaf) = leaf.take() {
                    profile.add(&frames, &leaf);
                }
                frames.clear();
                placing = false;
                continue;
            }
            if !line.starts_with('\t') {
                if placing {
                    if let (Some(frame), Some((file, number))) = (frames.last_mut(), place(line)) {
                        if frame.file.is_empty() {
                            frame.file = file;
                        }
                        frame.line = Some(number);
                    }
                }
                placing = false;
                continue;
            }
            let frame = line.trim().split_once(' ').map_or("", |(_, rest)| rest);
            // An inlined call has a name and no object file.
            let (symbol, object) = match frame.rfind(" (") {
                Some(at) if frame.ends_with(')') => (&frame[..at], &frame[at..]),
                _ => (frame, ""),
            };
            let index = (object == ours).then(|| symbol.strip_prefix("ray.")).flatten();
            let function = match index.and_then(|n| n.parse::<usize>().ok()).and_then(|n| names.get(n)) {
                Some((name, file)) => Some((name.clone(), shown(file))),
                None => object.is_empty().then(|| (symbol.to_string(), String::new())),
            };
            leaf.get_or_insert_with(|| function.as_ref().map_or_else(|| symbol.to_string(), |f| f.0.clone()));
            placing = function.is_some();
            frames.extend(function.map(|(function, file)| Frame { function, file, line: None }));
        }
        profile
    }

    fn add(&mut self, frames: &[Frame], leaf: &str) {
        self.samples += 1;
        // A recursive function counts once.
        let mut seen = HashSet::new();
        for (depth, frame) in frames.iter().enumerate() {
            let key = (frame.function.clone(), frame.file.clone());
            if seen.insert(key.clone()) {
                self.functions.entry(key.clone()).or_default().1 += 1;
            }
            if depth == 0 {
                self.functions.entry(key).or_default().0 += 1;
                if let Some(line) = frame.line {
                    *self.lines.entry((frame.file.clone(), line, frame.function.clone())).or_default() += 1;
                }
            }
        }
        if frames.first().is_none_or(|frame| frame.function != leaf) {
            *self.runtime.entry(leaf.to_string()).or_default() += 1;
        }
    }

    fn report(&self) -> Value {
        let percent = |n: u64| (n as f64 * 1000.0 / self.samples.max(1) as f64).round() / 10.0;
        let mut functions: Vec<_> = self.functions.iter().collect();
        functions.sort_by(|a, b| (b.1 .0, b.1 .1, a.0).cmp(&(a.1 .0, a.1 .1, b.0)));
        let mut lines: Vec<_> = self.lines.iter().collect();
        lines.sort_by(|a, b| (b.1, a.0).cmp(&(a.1, b.0)));
        let mut runtime: Vec<_> = self.runtime.iter().collect();
        runtime.sort_by(|a, b| (b.1, a.0).cmp(&(a.1, b.0)));
        json!({
            "samples": self.samples,
            "cpu_seconds": (self.samples as f64 * 1000.0 / f64::from(FREQUENCY)).round() / 1000.0,
            "functions": functions.iter().take(LISTED).map(|((name, file), (own, total))| json!({
                "function": name, "file": file,
                "self": own, "self_percent": percent(*own),
                "total": total, "total_percent": percent(*total),
            })).collect::<Vec<_>>(),
            "lines": lines.iter().take(LISTED).map(|((file, line, name), own)| json!({
                "file": file, "line": line, "function": name,
                "self": own, "self_percent": percent(**own),
            })).collect::<Vec<_>>(),
            "runtime": runtime.iter().take(LISTED).map(|(symbol, own)| json!({
                "symbol": symbol, "self": own, "self_percent": percent(**own),
            })).collect::<Vec<_>>(),
        })
    }
}

fn print(report: &Value) {
    let samples = report["samples"].as_u64().unwrap_or(0);
    println!("\nprofile: {samples} samples, {} s of CPU time in user code", report["cpu_seconds"]);
    if samples < 100 {
        println!("few samples: shares are rough; run it on more work");
    }
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    let rows = |key: &str| report[key].as_array().cloned().unwrap_or_default();
    println!("\n  self%  total%  function");
    for row in rows("functions") {
        let share = |key: &str| row[key].as_f64().unwrap_or(0.0);
        let (name, file) = (text(&row["function"]), text(&row["file"]));
        println!("  {:>5}  {:>6}  {name}  {file}", share("self_percent"), share("total_percent"));
    }
    println!("\n  self%  line");
    for row in rows("lines") {
        let share = row["self_percent"].as_f64().unwrap_or(0.0);
        let (file, name) = (text(&row["file"]), text(&row["function"]));
        println!("  {share:>5}  {file}:{}  in {name}", row["line"]);
    }
    println!("\n  self%  runtime and libraries, part of the above");
    for row in rows("runtime") {
        println!("  {:>5}  {}", row["self_percent"].as_f64().unwrap_or(0.0), text(&row["symbol"]));
    }
    println!("\nsamples kept in {}", text(&report["data"]));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charges_runtime_time_to_the_ray_line() {
        let script = "\t 42 ray_alloc (/p)\n  p[42]\n\t 43 square\n  /s/q.ray:6 (inlined)\n\t 43 ray.1 (/p)\n  /s/q.ray:14\n\t 44 main (/p)\n  p[44]\n\n";
        let report = Profile::read(
            script,
            Path::new("/p"),
            &[("x".into(), "/s/q.ray".into()), ("sum".into(), "/s/q.ray".into())],
        )
        .report();
        assert_eq!(report["samples"], 1);
        assert_eq!(report["functions"][0]["function"], "square");
        assert_eq!(report["functions"][1]["total"], 1);
        assert_eq!(report["lines"][0]["line"], 6);
        assert_eq!(report["runtime"][0]["symbol"], "ray_alloc");
    }
}
