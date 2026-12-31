"""Rebuild benchmark: cold, no-op, no-op new output, edit, revert, flags.

    python3 benchmarks/rebuild.py [--rayline PATH] [--json]
"""
import hashlib, json, os, pathlib, shutil, statistics, subprocess, sys, tempfile, time

ROOT = pathlib.Path(__file__).resolve().parent
RUNS = int(os.environ.get("RUNS", "5"))
FUNCTIONS = int(os.environ.get("FUNCTIONS", "200"))
FUNCS = "\n".join(f"function f{i}(): Integer {{ return {i} }}" for i in range(1, FUNCTIONS + 1))
SUM = " + ".join(f"f{i}()" for i in range(1, FUNCTIONS + 1))
MAIN = """import console

{funcs}

function value(): Integer {{
  return {value}
}}

function main() uses console {{
  console.write(value() + {total})
}}

test "value" {{
  expect value() == {value}
}}
"""


def sha(path):
    return hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest()


def timed(command, cwd, env):
    start = time.perf_counter()
    process = subprocess.run(command, cwd=cwd, env=env, capture_output=True, text=True)
    elapsed = time.perf_counter() - start
    if process.returncode != 0:
        raise SystemExit(f"failed: {command}\n{process.stderr}\n{process.stdout}")
    return elapsed


def bench(rayline, work, env, label):
    project = work / label
    source = project / "source/main.ray"
    binary = project / "app"
    source.parent.mkdir(parents=True)
    (project / "rayline.toml").write_text('[package]\nname = "bench"\n')
    source.write_text(MAIN.format(funcs=FUNCS, total=SUM, value="0"))

    def build(out=binary):
        return timed([rayline, "build", "-o", str(out)], project, env)

    def write(value):
        source.write_text(MAIN.format(funcs=FUNCS, total=SUM, value=value))

    def test():
        return timed([rayline, "test"], project, env)

    # First build populates runtime, artifact and object caches.
    cold = build()
    cases = {"cold": [cold]}
    # Warm-up and no-op builds.
    build()
    cases["noop_same"] = [build() for _ in range(RUNS)]
    cases["noop_newout"] = [build(project / f"app{i}") for i in range(RUNS)]
    edits, reverts, tests = [], [], []
    for i in range(RUNS):
        write(str(i + 1))
        edits.append(build())
        write("0")
        reverts.append(build())
        tests.append(test())
    cases["edit"] = edits
    cases["revert"] = reverts
    cases["test"] = tests
    # Test verdict cache: cold, cached no-op and test after an edit.
    shutil.rmtree(project / "target/ray/test-cache", ignore_errors=True)
    cases["test_cold"] = [test()]
    cases["test_cached"] = [test() for _ in range(RUNS)]
    test_edits = []
    for i in range(RUNS):
        write(str(i + 1))
        test_edits.append(test())
        write("0")
    cases["test_edit"] = test_edits
    return {name: {"median_ms": round(statistics.median(values) * 1000, 2), "runs": len(values)} for name, values in cases.items()}


def main():
    as_json = "--json" in sys.argv
    rayline = os.environ.get("RAYLINE", "rayline")
    if "--rayline" in sys.argv:
        rayline = sys.argv[sys.argv.index("--rayline") + 1]
    shard_size = os.environ.get("RAYLINE_SHARD_SIZE")
    if "--shard-size" in sys.argv:
        shard_size = sys.argv[sys.argv.index("--shard-size") + 1]
    with tempfile.TemporaryDirectory(prefix="rayline-rebuild-") as temporary:
        work = pathlib.Path(temporary)
        cache = work / "cache"
        env = os.environ.copy()
        env["RAYLINE_CACHE"] = str(cache)
        env["HOME"] = str(work / "home")
        if shard_size:
            env["RAYLINE_SHARD_SIZE"] = shard_size
        (work / "home").mkdir()
        result = bench(rayline, work, env, "proj")
    if as_json:
        print(json.dumps({"rayline": rayline, "runs": RUNS, "results": result}, indent=2))
    else:
        print(f"{'case':<14}{'median ms':>12}")
        for name, value in result.items():
            print(f"{name:<14}{value['median_ms']:>12.2f}")


if __name__ == "__main__":
    main()
