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

## The REPL

The prompt keeps every declaration for the rest of the session, prints the value of an expression and accepts blocks over several lines:

```
ray> local total = 0
ray> for index = 1, 10 do
  ...   total += index
  ... end
ray> total
55
ray> "total: " .. total
total: 55
ray> if total > 50 then
  ...   print("big")
  ... end
big
```

A value of `null` is not printed, so `print(...)` never shows a stray `null` after its own output.

Commands:

| Command  | Effect                               |
| -------- | ------------------------------------ |
| `:help`  | List the commands                    |
| `:list`  | Print the accumulated session source |
| `:reset` | Forget every declaration             |
| `:quit`  | Leave the prompt                     |

Because the language compiles to native code, each entry rebuilds and reruns the whole session through clang, and only the new output is shown. That keeps the semantics identical to writing the same program in a file, at the cost of a few hundred milliseconds per entry.

Piping a script also works:

```bash
printf 'local value = 6\nvalue * 7\n' | pnpm repl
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
| `@ray/syntax`    | Primitives: source positions, spans, diagnostics, tokens and token kinds          |
| `@ray/lexer`     | Turns source text into tokens                                                     |
| `@ray/parser`    | Abstract syntax tree and recursive descent parser                                 |
| `@ray/validator` | Type system and static analysis                                                   |
| `@ray/generator` | LLVM IR generation                                                                |
| `@ray/compiler`  | Pipeline orchestration and toolchain invocation                                   |
| `@ray/runtime`   | C runtime: tagged values, strings, tables, arrays, closures and garbage collector |
| `@ray/repl`      | Interactive prompt                                                                |

The compiler is a pipeline of classes, one per stage, and every stage is usable on its own. The grammar in [docs/grammar.ebnf](docs/grammar.ebnf) is the canonical written specification of the syntax.

## Language support in 1.0.0-beta.1

Supported:

- `local` and `const` declarations, assignment, compound assignment
- Numbers (`f64`), strings, booleans and `null`
- Arithmetic, comparison, logic and concatenation operators
- `if` / `elseif` / `else`, `while`, `repeat`, numeric `for`, `do`
- `break`, `continue` and `return`
- Functions, recursion and closures with shared captured variables
- Records (`{ x = 1 }`), arrays (`{ 1, 2, 3 }`), field and index access
- Methods through the receiver (`value:method()`)
- `if` expressions, type annotations, unions and optionals
- Type aliases with `type`
- String interpolation with backticks
- Modules with `export` / `import`, import aliases and cycle detection
- `print` and `tostring`

Not supported yet:

- Generic type parameters on functions and aliases
- Type aliases exported across modules
- Dynamic table keys (`value[key]` on records)
- Metatables, variadic parameters and attributes

Every unsupported construct produces an explicit "not supported yet" diagnostic instead of being silently ignored.

## Types

```ray
type Point = { x: number, y: number }

local origin: Point = { x = 0, y = 0 }
```

Aliases are resolved at compile time and erased from the generated code. They are module local, must be declared before they are used, and a cycle is a compile error.

## Interpolation

```ray
local name = "world"
print(`hello {name}`)

local point = { x = 4 }
print(`x is {point.x}, doubled {point.x * 2}`)
```

Backtick strings accept any number or string expression inside `{}`; anything else is a type error.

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

## Performance

`pnpm benchmark` compiles three programs with Ray and the same programs with clang, then reports the median of five runs:

| Program                         | Ray     | C (`-O2`) | Ratio |
| ------------------------------- | ------- | --------- | ----- |
| `sum` (10M numeric iterations)  | 10.7 ms | 9.3 ms    | 1.2x  |
| `fib` (`fib(30)`, 1.6M calls)   | 43.7 ms | 6.1 ms    | 7.2x  |
| `strings` (200k concatenations) | 71.7 ms | 30.8 ms   | 2.3x  |

Numeric code stays close to C because locals that cannot hold a heap reference skip root registration and stay in registers. Function calls are the main gap: every call goes through the closure pointer and boxes its arguments, which is the next thing to work on.

## Development

```bash
pnpm check     # type check, lint, format check and tests
pnpm test      # unit and end-to-end tests
pnpm repl      # interactive prompt
pnpm benchmark # compare Ray against clang
```

Every package is type checked as a project reference, and the end-to-end tests compile real programs with clang and execute them.

Tests live in `tests/` and mirror the `source/` tree: `source/lexer/Lexer.ts` is covered by `tests/lexer/Lexer.test.ts`.
