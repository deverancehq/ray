---
name: packages
description: Use when creating a Ray project or library, editing rayline.toml, adding or updating dependencies, setting up a workspace or publishing a version.
---

# Packages

`rayline --help` lists the commands, `rayline <command> --help` one of them.

- `rayline new <name>` makes a program (`source/main.ray`), `rayline new package <name>` a library (`source/index.ray`, imported by its name). Names of Ray's libraries, and `app`, are rejected.
- `rayline.toml` sections: `[package]`, `[dependencies]`, `[workspace]`, `[overrides]`, `[hooks]`. Unknown keys are errors.
- Dependencies: `{ git = "..", version = "1.0.0" }` (plus `package = "member"`), `{ path = "../x" }`, `{ workspace = true }`. Versions are exact tags, not ranges.
- `rayline add host/user/repo@1.2.0`, `repo#member@1.2.0`, a catalog name (`rayline search`), or a workspace member name.
- `rayline.lock` is generated. Also `remove`, `update [name] [--latest]`, `outdated`, `list`, `why name`, `vendor`, `clean`.

## Dependency permissions

`add` succeeds even when the package needs permissions you have not granted; it prints `asks for:` and `not granted:`, and the next `check` fails:

```text
error[permission]: `greetlib` asks for `files("data")`, which is not allowed
```

Grant with `rayline add greetlib --allow files:data` or `allow = ["files:data", "network:host", "ffi"]` in the manifest. Read the package before granting; `ffi` bypasses memory safety.

## Workspaces

Root manifest: `[workspace]` with `members = ["apps/*", "packages/*"]`, one lock. Create members with `cd apps && rayline new web`; inside it, `rayline add util` writes `util = { workspace = true }`. At the root, commands take every member; `-r` and `--filter name|a*|name...|...name|!name` choose.

## Publishing

There is no registry and no `publish` command. Set `version` in the manifest and push a Git tag: `v1.2.0` or `1.2.0`, or `name@1.2.0` for a member of a monorepo. A catalog is a Git repository with `catalog.toml` (`[packages]` `name = "url"`).

## Mistakes and real errors

| Action | Message |
|---|---|
| `rayline new app` | ``app` is not a valid package name` |
| `add` again to change `allow` | ``greetlib` is already a dependency` (edit the manifest, or `remove` first) |
| `add` a URL without `@version` | ``..` is not in the workspace; a repository is written `repo@version`` |
| `rayline run -r` with a library member | `there is no `function main()` in source/main.ray` |
| command outside a project | `there is no `rayline.toml` here; create one with `rayline new`` |
| `remove` an unknown name | ``nothere` is not a dependency` |

No `install`, scripts, postinstall or two versions of one package (resolve with `[overrides]`).
