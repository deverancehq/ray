# Ray

Ray is a statically typed programming language with a concise, Luau-inspired syntax that compiles to native code through LLVM.

## Requirements

- Node.js 22 or newer
- pnpm 12
- clang with LLVM 15 or newer on the `PATH`

## Quick start

```bash
pnpm install
pnpm build
pnpm repl
```

```
ray> print("hello " .. 6 * 7)
hello 42
```

## Using the compiler as a library

```typescript
import { Compiler } from '@ray/compiler';

const compiler = new Compiler();

const result = compiler.run('print(1 + 2)', '/tmp/program');

console.log(result.standardOutput);
```

`Compiler` exposes the whole pipeline:

```typescript
const compilation = compiler.compile(source);

compilation.hasErrors;
compilation.intermediateRepresentation;
compilation.formatDiagnostics('main.ray');
```

`compiler.build(source, outputPath)` writes the binary plus a `<outputPath>.ll` file next to it, and `compiler.run(source, outputPath)` builds and executes it.

## Packages

| Package          | Responsibility                                                                    |
| ---------------- | --------------------------------------------------------------------------------- |
| `@ray/syntax`    | Source positions, diagnostics, tokens and the lexer                               |
| `@ray/parser`    | Abstract syntax tree and recursive descent parser                                 |
| `@ray/validator` | Type system and static analysis                                                   |
| `@ray/generator` | LLVM IR generation                                                                |
| `@ray/compiler`  | Pipeline orchestration and toolchain invocation                                   |
| `@ray/runtime`   | C runtime: tagged values, strings, tables, arrays, closures and garbage collector |
| `@ray/repl`      | Interactive prompt                                                                |

The compiler is a pipeline of classes, one per stage, and every stage is usable on its own. The grammar in [packages/syntax/source/grammar.ebnf](packages/syntax/source/grammar.ebnf) is the canonical written specification of the syntax.

## Language support in 1.0.0-beta.1

Supported:

- `local` and `const` declarations, assignment, compound assignment
- Numbers (`f64`), strings, booleans and `nil`
- Arithmetic, comparison, logic and concatenation operators
- `if` / `elseif` / `else`, `while`, `repeat`, numeric `for`, `do`
- `break`, `continue` and `return`
- Functions, recursion and closures with shared captured variables
- Records (`{ x = 1 }`), arrays (`{ 1, 2, 3 }`), field and index access
- Methods through the receiver (`value:method()`)
- `if` expressions, type annotations, unions and optionals
- Modules with `export` / `import`, import aliases and cycle detection
- `print` and `tostring`

Not supported yet:

- Generic types and `type` declarations
- String interpolation
- Dynamic table keys (`value[key]` on records)
- Metatables, variadic parameters and attributes

Interpolation and generics produce an explicit "not supported yet" diagnostic instead of being silently ignored.

## Modules

A module exports `const` and `function` declarations:

```ray
export const answer = 42

export function double(value: number): number
  return value * 2
end
```

Another module imports them, optionally renaming them:

```ray
import { answer, double as twice } from "./math"

print(answer .. " " .. twice(2))
```

Imports are resolved statically and relatively, evaluated once per process, and typed: the exported function keeps its signature, so the validator rejects `double("text")` at compile time. A missing module, a missing export and a circular import are all compile errors.

`Compiler.compileProject(entryPath)` and `Compiler.runProject(entryPath, outputPath)` compile a file together with everything it imports in a single LLVM module.

## Runtime model

Every value is a 16-byte tagged value (`tag`, `payload`). Numbers are `f64`, strings are immutable, records and arrays are heap objects, and functions are closures that capture their free variables by reference through heap cells.

Memory is managed by a conservative mark and sweep garbage collector that scans registered roots, the closure captures and the native stack. Generated functions register every local slot, so the collector never needs cooperation from the optimiser.

## Development

```bash
pnpm check     # type check, lint, format check and tests
pnpm test      # unit and end-to-end tests
pnpm repl      # interactive prompt
```

Every package is type checked as a project reference, and the end-to-end tests compile real programs with clang and execute them.
