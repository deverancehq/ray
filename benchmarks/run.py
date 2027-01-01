"""Builds every `name.ray` / `name.rs` pair and compares them.

    python3 benchmarks/run.py            # needs rayline, rustc and clang
    python3 benchmarks/run.py --json     # machine-readable report
Both check integer overflow. Times are the best and median of RUNS runs after
one warm-up run.
"""
import json, os, pathlib, platform, statistics, subprocess, sys, tempfile, time

HERE = pathlib.Path(__file__).resolve().parent
RAYLINE = os.environ.get("RAYLINE", "rayline")
RUNS = int(os.environ.get("RUNS", "7"))
# Passed to both programs as their only argument.
INPUTS = {
    "arithmetic": 12345,
    "closures": 2000000,
    "decimal": 3000000,
    "fib": 35,
    "map": 1,
    "pipeline": 500000,
    "sort": 7,
    "text": 40000,
    "trees": 17,
}


def build(command, cwd):
    start = time.perf_counter()
    process = subprocess.Popen(command, cwd=cwd, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    _, status, usage = os.wait4(process.pid, 0)
    error = process.stderr.read().decode()
    process.stderr.close()
    process.returncode = os.waitstatus_to_exitcode(status)
    if process.returncode:
        sys.exit(f"{' '.join(command)} failed: {error}")
    return time.perf_counter() - start, usage.ru_maxrss / 1024


def measure(binary, argument):
    best, peak, output = float("inf"), 0, b""
    samples = []
    for iteration in range(RUNS + 1):
        start = time.perf_counter()
        child = subprocess.Popen([binary, str(argument)], stdout=subprocess.PIPE)
        output = child.stdout.read()
        _, status, usage = os.wait4(child.pid, 0)
        child.returncode = os.waitstatus_to_exitcode(status)
        elapsed = time.perf_counter() - start
        if child.returncode:
            sys.exit(f"{binary} failed with {child.returncode}")
        if iteration == 0:
            continue  # warm-up
        samples.append(elapsed)
        best = min(best, elapsed)
        peak = max(peak, usage.ru_maxrss)
    return {
        "best": best,
        "median": statistics.median(samples),
        "peak_mb": peak / 1024,
        "samples": len(samples),
        "output": output.decode().strip(),
    }


def main():
    as_json = "--json" in sys.argv[1:]
    rows = []
    with tempfile.TemporaryDirectory() as work:
        if not as_json:
            print(f"runs: {RUNS} (+1 warm-up), host: {platform.node()}, load: {os.getloadavg()[0]:.1f}")
            print(
                f"{'benchmark':<12}{'ray':>9}{'rust':>9}{'ratio':>8}{'ray MB':>10}{'rust MB':>9}"
                f"{'build ray':>12}{'build rust':>12}"
            )
        for source in sorted(HERE.glob("*.ray")):
            name = source.stem
            ray, rust = f"{work}/{name}_ray", f"{work}/{name}_rust"
            ray_build, ray_build_mb = build([RAYLINE, "build", str(source), "-o", ray], work)
            rust_build, rust_build_mb = build(
                ["rustc", "-C", "opt-level=3", "-C", "overflow-checks=on", "-o", rust, str(source.with_suffix(".rs"))],
                work,
            )
            a = measure(ray, INPUTS[name])
            b = measure(rust, INPUTS[name])
            if a["output"] != b["output"]:
                sys.exit(f"{name}: different results: {a['output']!r} and {b['output']!r}")
            row = {
                "name": name,
                "input": INPUTS[name],
                "ray": a,
                "rust": b,
                "ratio_best": a["best"] / b["best"],
                "ratio_median": a["median"] / b["median"],
                "build_ray_s": ray_build,
                "build_rust_s": rust_build,
                "build_ray_mb": ray_build_mb,
                "build_rust_mb": rust_build_mb,
            }
            rows.append(row)
            if not as_json:
                print(
                    f"{name:<12}{a['best']:>8.3f}s{b['best']:>8.3f}s{a['best'] / b['best']:>7.2f}x"
                    f"{a['peak_mb']:>10.0f}{b['peak_mb']:>9.0f}{ray_build:>11.2f}s{rust_build:>11.2f}s"
                )
    if as_json:
        print(json.dumps({
            "runs": RUNS,
            "warmup": 1,
            "host": platform.node(),
            "load": os.getloadavg()[0],
            "benchmarks": rows,
        }, indent=2))


if __name__ == "__main__":
    main()
