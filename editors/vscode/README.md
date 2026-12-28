# Rose for Visual Studio Code

Errors with fixes, completion, hover, navigation, rename, refactorings, formatting and semantic highlighting, all from `roseline lsp`. Tests show in the Testing view and run one at a time.

## Install

```bash
cargo install --locked --path crates/roseline
```

```bash
cd editors/vscode && npm install && npm run package && code --install-extension rose-0.9.0.vsix
```

`roseline.path` sets the executable when it is not on `PATH` or in `~/.cargo/bin`.

## Develop

`npm test` checks the grammar and the activation. The language itself is tested in `crates/roseline/tests/lsp.rs`.
