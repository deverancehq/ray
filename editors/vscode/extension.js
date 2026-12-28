// Starts `roseline lsp` and turns its code lenses into actions. Everything
// about the language lives in the server.
const { execFile } = require("child_process");
const fs = require("fs");
const os = require("os");
const path = require("path");
const vscode = require("vscode");
const { LanguageClient, TransportKind } = require("vscode-languageclient/node");

let client;

/** The executable: the setting, then PATH, then where `cargo install` puts it. */
function roseline() {
  const configured = vscode.workspace.getConfiguration("roseline").get("path");
  if (configured) return configured;
  const name = process.platform === "win32" ? "roseline.exe" : "roseline";
  const directories = (process.env.PATH || "").split(path.delimiter);
  directories.push(path.join(os.homedir(), ".cargo", "bin"));
  return directories.map((d) => path.join(d, name)).find((f) => fs.existsSync(f)) || name;
}

/** The nearest directory with a manifest, if any. */
function projectOf(file) {
  let directory = path.dirname(file);
  for (;;) {
    if (fs.existsSync(path.join(directory, "roseline.toml"))) return directory;
    const parent = path.dirname(directory);
    if (parent === directory) return undefined;
    directory = parent;
  }
}

/** Runs a roseline command in a task terminal, without a shell. */
function task(command, uri, only) {
  const target = uri ? vscode.Uri.parse(uri) : vscode.window.activeTextEditor?.document.uri;
  if (!target) {
    vscode.window.showErrorMessage("Open a .rose file first.");
    return;
  }
  const project = projectOf(target.fsPath);
  // A lone file is named; a project is run from its directory.
  const args = project ? [command] : [command, target.fsPath];
  if (only) args.push("--only", only);
  const run = new vscode.Task(
    { type: "roseline", command },
    vscode.TaskScope.Workspace,
    command,
    "roseline",
    new vscode.ProcessExecution(roseline(), args, { cwd: project || path.dirname(target.fsPath) }),
  );
  return vscode.tasks.executeTask(run);
}

/** The `test "name"` blocks of a file, with the line of each. */
function testsIn(text) {
  return text.split("\n").flatMap((line, at) => {
    const found = /^test\s+"((?:[^"\\]|\\.)*)"/.exec(line);
    return found ? [{ name: found[1], at }] : [];
  });
}

/** Each test in the Testing view, run one at a time with `--only`. */
function testExplorer(context) {
  const controller = vscode.tests.createTestController("roseline", "Rose");
  const refresh = (uri, text) => {
    const file = controller.createTestItem(uri.toString(), path.basename(uri.fsPath), uri);
    const children = testsIn(text).map(({ name, at }) => {
      const child = controller.createTestItem(name, name, uri);
      child.range = new vscode.Range(at, 0, at, 0);
      return child;
    });
    file.children.replace(children);
    if (children.length) controller.items.add(file);
    else controller.items.delete(file.id);
  };
  const read = (uri) => refresh(uri, fs.readFileSync(uri.fsPath, "utf8"));
  const run = async (request, token) => {
    const results = controller.createTestRun(request);
    const wanted = request.include || [...controller.items].map(([, item]) => item);
    const leaves = wanted.flatMap((item) => (item.range ? [item] : [...item.children].map(([, child]) => child)));
    for (const item of leaves) {
      if (token.isCancellationRequested) break;
      results.started(item);
      const file = item.uri.fsPath;
      const project = projectOf(file);
      const args = project ? ["test", "--only", item.id] : ["test", file, "--only", item.id];
      const options = { cwd: project || path.dirname(file) };
      await new Promise((done) => {
        execFile(roseline(), args, options, (error, stdout, stderr) => {
          if (error) results.failed(item, new vscode.TestMessage(`${stdout}${stderr}`));
          else results.passed(item);
          done();
        });
      });
    }
    results.end();
  };
  controller.createRunProfile("Run", vscode.TestRunProfileKind.Run, run, true);
  const watcher = vscode.workspace.createFileSystemWatcher("**/*.rose");
  watcher.onDidCreate(read);
  watcher.onDidChange(read);
  watcher.onDidDelete((uri) => controller.items.delete(uri.toString()));
  vscode.workspace.findFiles("**/*.rose", "**/target/**").then((found) => found.forEach(read));
  context.subscriptions.push(controller, watcher);
}

function start(context) {
  if (!vscode.workspace.isTrusted) return;
  const server = { command: roseline(), args: ["lsp"], transport: TransportKind.stdio };
  client = new LanguageClient(
    "roseline",
    "Rose",
    { run: server, debug: server },
    {
      documentSelector: [{ scheme: "file", language: "rose" }],
      synchronize: { fileEvents: vscode.workspace.createFileSystemWatcher("**/{*.rose,roseline.toml}") },
    },
  );
  return client.start().catch((error) => {
    vscode.window.showErrorMessage(
      `Could not start roseline (${error.message}). Set "roseline.path" or run \`cargo install --path crates/roseline\`.`,
    );
  });
}

async function activate(context) {
  const register = (name, run) => context.subscriptions.push(vscode.commands.registerCommand(name, run));
  register("roseline.restart", async () => {
    await client?.stop().catch(() => {});
    await start(context);
  });
  for (const command of ["check", "run", "test", "build"]) {
    register(`roseline.${command}`, (uri, only) => task(command, typeof uri === "string" ? uri : undefined, only));
  }
  register("roseline.references", (uri, position, locations) => {
    const range = (r) => new vscode.Range(r.start.line, r.start.character, r.end.line, r.end.character);
    return vscode.commands.executeCommand(
      "editor.action.showReferences",
      vscode.Uri.parse(uri),
      new vscode.Position(position.line, position.character),
      locations.map((l) => new vscode.Location(vscode.Uri.parse(l.uri), range(l.range))),
    );
  });
  context.subscriptions.push(
    vscode.workspace.onDidGrantWorkspaceTrust(() => {
      testExplorer(context);
      return start(context);
    }),
  );
  if (vscode.workspace.isTrusted) testExplorer(context);
  await start(context);
}

function deactivate() {
  return client?.stop();
}

module.exports = { activate, deactivate };
