---
name: tooling
description: Use when checking, formatting, running, building, profiling or inspecting Ray code with the rayline CLI, writing project tasks, installing Git hooks or setting up an editor.
---

# rayline

`rayline --help` is the list, `rayline <command> --help` one command, `rayline guide tools` the short tour.

- Loop: `rayline check`, `rayline format`, `rayline test`. Then `run [file] [-- args]` or `build [-o path]`.
- `check --fix` applies only safe fixes, `--strict` adds unused parameters and `_` locals, `--full` ignores what is cached. `--json` on the reporting commands gives `{ok, diagnostics[...]}` with fixes: prefer it over parsing text.
- Before writing a call: `rayline doc files.read`. Before changing a function: `rayline show name --callers`.
- `rayline explain <code>` for any `error[code]`.
- `audit` (what the program can touch), `bench`, `profile` (needs Linux `perf`), `build --explain-cost`, `test --coverage`.
- `rayline task [name]` runs `tasks/<name>.ray`, which has its own `main`; `///` on it describes the task.
- `rayline hooks install` (in a Git repository) installs `[hooks]` of `rayline.toml`. A new project formats and checks on commit and tests on push.
- A single `.ray` file works with `check`, `run` and `test` without a project.
- `check`, `build` and `run` check the test files too: a broken test blocks them.
- Exit codes: compile error 1, panic 101, permission refused at run time 102.
- Environment: `RAYLINE_NO_CACHE`, `RAYLINE_CACHE`, `RAYLINE_CATALOG`, `RAY_PARALLEL_LIMIT`.

## Editor

`rayline lsp` speaks over standard input (diagnostics, fixes, hover, rename, completion, formatting, semantic highlighting). The VS Code extension is `editors/vscode` in the Ray repository; `rayline.path` points it at the binary.

## Habits that fail

| Habit | Ray |
|---|---|
| `rayline fmt` | `format` (`unknown command `fmt``) |
| `lint` | `check --strict` |
| `install`, `publish` | `add`; a Git tag (`ray:packages`) |
| committing unformatted code | the default pre-commit hook runs `format --check` |
