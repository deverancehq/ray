"""Builds every `name.rose` / `name.rs` pair and compares them.

    python3 benchmarks/run.py            # needs roseline, rustc and clang
Both check integer overflow. Times are the best of five runs.
"""
import os, pathlib, subprocess, sys, tempfile, time

HERE = pathlib.Path(__file__).resolve().parent
ROSELINE = os.environ.get("ROSELINE", "roseline")
RUNS = 5
# Passed to both programs as their only argument.
INPUTS = {"arithmetic": 12345, "closures": 2000000, "fib": 35, "map": 1, "sort": 7, "text": 40000, "trees": 17}


def build(command, cwd):
    start = time.perf_counter()
    subprocess.run(command, cwd=cwd, check=True, capture_output=True)
    return time.perf_counter() - start


def measure(binary, argument):
    best, peak, output = float("inf"), 0, b""
    for _ in range(RUNS):
        start = time.perf_counter()
        child = subprocess.Popen([binary, str(argument)], stdout=subprocess.PIPE)
        output = child.stdout.read()
        _, status, usage = os.wait4(child.pid, 0)
        child.returncode = os.waitstatus_to_exitcode(status)
        best = min(best, time.perf_counter() - start)
        peak = max(peak, usage.ru_maxrss)
        if child.returncode:
            sys.exit(f"{binary} failed with {child.returncode}")
    return best, peak / 1024, output.decode().strip()


with tempfile.TemporaryDirectory() as work:
    print(f"{'benchmark':<12}{'rose':>9}{'rust':>9}{'ratio':>8}{'rose MB':>10}{'rust MB':>9}{'build rose':>12}{'build rust':>12}")
    for source in sorted(HERE.glob("*.rose")):
        name = source.stem
        rose, rust = f"{work}/{name}_rose", f"{work}/{name}_rust"
        rose_build = build([ROSELINE, "build", str(source), "-o", rose], work)
        rust_build = build(
            ["rustc", "-C", "opt-level=3", "-C", "overflow-checks=on", "-o", rust, str(source.with_suffix(".rs"))], work
        )
        a_time, a_memory, a_output = measure(rose, INPUTS[name])
        b_time, b_memory, b_output = measure(rust, INPUTS[name])
        if a_output != b_output:
            sys.exit(f"{name}: different results: {a_output!r} and {b_output!r}")
        print(
            f"{name:<12}{a_time:>8.3f}s{b_time:>8.3f}s{a_time / b_time:>7.2f}x{a_memory:>10.0f}{b_memory:>9.0f}"
            f"{rose_build:>11.2f}s{rust_build:>11.2f}s"
        )
