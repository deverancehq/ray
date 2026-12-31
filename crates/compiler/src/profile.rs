//! Lightweight phase timing for `--self-profile-json`.
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

struct State {
    started: Option<Instant>,
    phases: BTreeMap<String, u64>,
    metrics: BTreeMap<String, i64>,
}

static ENABLED: AtomicBool = AtomicBool::new(false);

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(State { started: None, phases: BTreeMap::new(), metrics: BTreeMap::new() }))
}

pub fn enable() {
    ENABLED.store(true, Ordering::Relaxed);
    if let Ok(mut state) = state().lock() {
        state.started = Some(Instant::now());
    }
}

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn record(name: &str, elapsed: Duration) {
    if !is_enabled() {
        return;
    }
    if let Ok(mut state) = state().lock() {
        *state.phases.entry(name.to_string()).or_default() += elapsed.as_nanos() as u64;
    }
}

pub fn time<T>(name: &str, run: impl FnOnce() -> T) -> T {
    if !is_enabled() {
        return run();
    }
    let start = Instant::now();
    let value = run();
    record(name, start.elapsed());
    value
}

pub fn metric(name: &str, value: i64) {
    if !is_enabled() {
        return;
    }
    if let Ok(mut state) = state().lock() {
        state.metrics.insert(name.to_string(), value);
    }
}

fn escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

pub fn report() -> String {
    let state = match state().lock() {
        Ok(state) => state,
        Err(_) => return "{}".into(),
    };
    let wall = state.started.map_or(0, |start| start.elapsed().as_nanos() as u64);
    let phases: Vec<String> = state.phases.iter().map(|(name, ns)| format!("\"{}\":{}", escape(name), ns)).collect();
    let metrics: Vec<String> =
        state.metrics.iter().map(|(name, value)| format!("\"{}\":{}", escape(name), value)).collect();
    format!(
        "{{\"schema\":1,\"wall_ns\":{wall},\"phases\":{{{}}},\"metrics\":{{{}}}}}",
        phases.join(","),
        metrics.join(",")
    )
}
