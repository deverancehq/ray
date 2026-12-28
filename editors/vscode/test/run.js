// The grammar colours a sample as expected, and the extension activates
// against a stand-in for the editor.
const assert = require("assert");
const fs = require("fs");
const path = require("path");
const Module = require("module");
const oniguruma = require("vscode-oniguruma");
const textmate = require("vscode-textmate");

const root = path.join(__dirname, "..");

async function grammar() {
  const wasm = fs.readFileSync(require.resolve("vscode-oniguruma/release/onig.wasm"));
  await oniguruma.loadWASM(wasm.buffer);
  const registry = new textmate.Registry({
    onigLib: Promise.resolve({
      createOnigScanner: (s) => new oniguruma.OnigScanner(s),
      createOnigString: (s) => new oniguruma.OnigString(s),
    }),
    loadGrammar: async () =>
      textmate.parseRawGrammar(fs.readFileSync(path.join(root, "syntaxes/rose.tmLanguage.json"), "utf8"), "rose.json"),
  });
  const rose = await registry.loadGrammar("source.rose");
  const sample = [
    "/// docs",
    'function load(id: Text): User fails LoadError uses network("a.com") {',
    '  print("hi {name.trim()} \\{") // note',
    "  mutable total = 1_000.5",
    "permission clock",
  ];
  let state = textmate.INITIAL;
  const found = [];
  for (const line of sample) {
    const result = rose.tokenizeLine(line, state);
    state = result.ruleStack;
    for (const t of result.tokens) found.push([line.slice(t.startIndex, t.endIndex), t.scopes.at(-1)]);
  }
  const scope = (text) => found.find(([t]) => t === text)?.[1];
  const expected = {
    "/// docs": "comment.line.documentation.rose",
    function: "storage.type.function.rose",
    load: "entity.name.function.rose",
    Text: "support.type.primitive.rose",
    User: "entity.name.type.rose",
    fails: "keyword.other.rose",
    uses: "keyword.other.uses.rose",
    network: "support.class.permission.rose",
    print: "entity.name.function.builtin.rose",
    trim: "entity.name.function.rose",
    "\\{": "constant.character.escape.rose",
    "// note": "comment.line.double-slash.rose",
    mutable: "storage.modifier.rose",
    "1_000.5": "constant.numeric.rose",
    "(": "meta.brace.round.rose",
    ".": "punctuation.accessor.rose",
    "{": "punctuation.definition.block.rose",
    permission: "storage.type.rose",
    clock: "support.class.permission.rose",
  };
  for (const [text, wanted] of Object.entries(expected)) assert.strictEqual(scope(text), wanted, `scope of ${text}`);
  // A popup of the editor has only the grammar: every word of what hover
  // shows must be coloured by it, as the server writes each kind.
  const popups = [
    "function greet(name: Text): Text fails Problem uses console",
    "name: Text",
    "mutable total: Integer",
    "User.name: Text",
    "Circle(center: Point, radius: Integer): Shape",
    "type User { id: UserId, home: shapes.Point }",
    "type Shape = Circle(radius: Integer) | Empty",
    "method List<Integer>.push(item: Integer): Unit",
    "property Text.length: Integer",
    "constant LIMIT",
    "module users",
    "type parameter T",
    "permission console",
    "function print(value) uses console",
  ];
  for (const line of popups) {
    for (const t of rose.tokenizeLine(line, textmate.INITIAL).tokens) {
      const word = line.slice(t.startIndex, t.endIndex);
      if (/^\p{L}/u.test(word)) assert.notStrictEqual(t.scopes.at(-1), "source.rose", `${word} in: ${line}`);
    }
  }
  // The braces of an interpolation are not those of a block, nor text.
  assert.ok(found.some(([t, s]) => t === "{" && s === "punctuation.definition.template-expression.begin.rose"));
}

async function activation() {
  const commands = new Map();
  let started;
  const vscode = {
    workspace: {
      isTrusted: true,
      getConfiguration: () => ({ get: () => "" }),
      createFileSystemWatcher: () => ({ onDidCreate() {}, onDidChange() {}, onDidDelete() {} }),
      findFiles: () => Promise.resolve([]),
      onDidGrantWorkspaceTrust: () => ({ dispose() {} }),
    },
    commands: { registerCommand: (name, run) => commands.set(name, run), executeCommand: () => {} },
    window: { showErrorMessage: (m) => assert.fail(m) },
    tests: { createTestController: () => ({ items: new Map(), createRunProfile: () => {} }) },
    TestRunProfileKind: { Run: 1 },
  };
  class LanguageClient {
    constructor(id, name, server, options) {
      started = { server, options };
    }
    start() {
      return Promise.resolve();
    }
    stop() {
      return Promise.resolve();
    }
  }
  const load = Module._load;
  Module._load = (request, ...rest) => {
    if (request === "vscode") return vscode;
    if (request === "vscode-languageclient/node") return { LanguageClient, TransportKind: { stdio: 0 } };
    return load(request, ...rest);
  };
  const extension = require("../extension.js");
  await extension.activate({ subscriptions: [] });
  Module._load = load;

  assert.deepStrictEqual(started.server.run.args, ["lsp"]);
  assert.strictEqual(started.options.documentSelector[0].language, "rose");
  const manifest = JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8"));
  for (const { command } of manifest.contributes.commands) assert.ok(commands.has(command), command);
  // The lens commands the server sends must exist too.
  for (const command of ["roseline.references", "roseline.run", "roseline.test"]) assert.ok(commands.has(command), command);
  // What the editor takes for a word is what a suggestion replaces. Without
  // the `u` flag, `\p{L}` is the letters p and L.
  const { wordPattern } = JSON.parse(fs.readFileSync(path.join(root, "language-configuration.json"), "utf8"));
  const words = "expect gree_2 niño".match(new RegExp(wordPattern.pattern, `g${wordPattern.flags}`));
  assert.deepStrictEqual(words, ["expect", "gree_2", "niño"]);
  for (const file of ["language-configuration.json", "snippets/rose.json"]) JSON.parse(fs.readFileSync(path.join(root, file), "utf8"));
}

grammar()
  .then(activation)
  .then(() => console.log("extension: grammar and activation pass"))
  .catch((error) => {
    console.error(error.message);
    process.exit(1);
  });
