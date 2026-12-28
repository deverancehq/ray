# Rose

A language compiled to native binaries and designed for agents. Files end in `.rose`; the compiler is **Roseline** (written in Rust, using LLVM).

Status: implemented in Roseline 0.9.0. What does not exist yet is listed in [Not in this version](#not-in-this-version).

## Principles

1. Familiar wins: a model should get it right the first time.
2. Whatever can fail or touch the system is visible in the signature.
3. One way to do each thing.
4. Every compiler error says how to fix it.

## Programs

A program starts at `function main()`, without parameters or result. It may declare `fails` and `uses`, and an error that leaves it stops the program.

```rose
function main() fails FileError
  uses console, files
{
  ...
}
```

The order is always: parameters, `: Result`, `fails Error`, `uses permission, permission`. A function without a result omits `: Result`. `return` is explicit. There are only `import`, `type`, `function` and `test` at the top level. Comments are `//`.

## Values

```rose
name = "Rose"          // does not change
mutable total = 0      // changes
total = total + 1
```

- There is no `let`, `var` or `const`.
- An unused variable is an error. A name from an outer scope cannot be redeclared.
- Value semantics: assigning or passing a value behaves like copying it.

## Literals

```rose
count = 1_000
price = 19.99                          // Decimal
ratio: Float = 0.5
title = "Hi {name}, {items.length} items\n"
json = "\{\"name\": \"Ann\"}"          // literal braces and quotes are escaped
numbers = [1, 2, 3]
nothing: List<Integer> = []
ages = {"ann": 31, "bob": 25}          // Map<Text, Integer>
mutable seen: Map<Integer, Boolean> = {}
```

- Escapes: `\n \t \r \" \\ \{ \} \$`. `{expression}` inside a text is interpolation and takes any value. `${` is an error, to catch the TypeScript form; write `\${` for a dollar before a value.
- A trailing comma is allowed in any list written over several lines.
- An empty `[]` or `{}` needs a type from its context or an annotation.

## Types

```rose
type UserId = Text
type User { id: UserId, email: Text }
type LoadError = NotFound(id: UserId) | Network(status: Integer)
```

- Basic types: `Text`, `Integer`, `Decimal`, `Float`, `Boolean`.
- `Decimal` is exact (money); `Float` is for fast computation. A literal such as `19.99` is a `Decimal` unless a `Float` is expected.
- Generics use `<>`: `List<Item>`, `Map<UserId, User>`.
- Types are nominal.
- There are no classes, `struct`, `null`, overloading or macros.
- A union with a single variant without fields is written `type E = | Only`.
- Overflow of `Integer` or `Decimal` and division by zero stop the program, naming the file and line.
- Polymorphism is unions with `match`.

A value that may be missing is `User?` and its absence is `none`. Check it with `match` before using it:

```rose
match find(id) {
  user: User => print(user.email)
  none       => print("not there")
}
```

## Constants

```rose
notFound = 404
public origin: Point = Point(x: 0, y: 0)
```

A name outside every function is a constant: literals, records, variants, operators and other constants, without calls. There are no global variables.

## Methods

A public function whose first parameter is a type of its own module can be called with a dot. It is the same function:

```rose
public function area(shape: Shape): Integer { ... }

area(shape)
shape.area()
```

## Records and variants

```rose
item = Item(name: "pen", price: 1.50)  // every field, by name when two share a type
shape = Circle(radius: 2)
tree = Leaf                            // a variant without fields has no parentheses
print(item.name)
```

Patterns take variant fields by position, with any name; `_` ignores one.

```rose
match shape {
  Circle(radius) => print(radius)
  Rectangle(width, _) => print(width)
  _ => {}
}
match value {
  number: Integer => print(number)     // binds the value of a `T?` or of a success
  none => print("missing")
}
```

A match arm is one statement or a `{ ... }` block.

## Functions

```rose
function load(id: UserId): User fails LoadError
  uses network("api.example.com")
{
  ...
}
```

- Types are required in the signature and inferred inside.
- Arguments must be named when two parameters share a type, except pairs with only one possible order (`start, end`, `from, to`, `minimum, maximum`).
- Blocks always use `{}`. No `;`.

## Errors

Errors are values; there are no exceptions.

```rose
fail NotFound(id: id)                                    // fail
user = try load(id)                                      // propagate
response = try http.get(url)
  or error => fail Network(status: error.status)         // convert
data = try files.read(path) or fail Missing(path: path)  // convert, ignoring the error
```

```rose
match load("42") {
  user: User      => print(user.email)
  NotFound(id)    => print("not found: {id}")
  Network(status) => print("HTTP {status}")
}
```

A `match` on a fallible call handles its success and its errors, without `try`. When the error is a record, one arm takes it by type:

```rose
match files.read("notes.txt") {
  text: Text => print(text)
  error: FileError => print(error.message)
}
```

`try` applies to the call alone, so `try count() > 0` compares its result. It always means "propagate": `match try find(id) { ... }` propagates the error and matches the value that is left.

`match` is exhaustive.

## `match` as a value

The last expression of each arm is its result. An arm may also `return`, `fail`, `break` or `continue`.

```rose
area = match shape {
  Circle(radius) => 3 * radius * radius
  Square(side) => side * side
}
```

## Anonymous functions

```rose
numbers.map(n => n * 10)
handler: (Integer, Integer) => Integer = (a, b) => a + b
build = (name: Text) => {
  return "hi {name}"
}
```

- A function type is written `(A, B) => C`. A named function is also a value.
- Parameter types come from the context, or are written.
- They capture by value: captured variables are read-only inside.
- They cannot fail: use `match try` inside, or a `for` loop.
- Their permissions are charged to the function that writes them, which is where the value is created.

## Generics

```rose
type Tree<T> = Leaf | Node(value: T, left: Tree<T>, right: Tree<T>)

function first<T>(items: List<T>): T? {
  ...
}
```

Type arguments are inferred. A generic function is checked once, where `T` supports only what every type does (copying, `==`, showing it), and compiled once per set of types.

## Permissions

`uses` declares what a function may touch. Without `uses`, nothing.

The list is fixed: `console`, `files`, `network` (outgoing), `listen` (accepting connections), `environment`, `process`, `clock`, `random`.

- A caller must declare the permissions of what it calls.
- `network("host")` is checked at compile time when the URL is known, and at run time when it is dynamic.
- There is no FFI: nothing can bypass permissions.

## Memory

Invisible: reference counting inserted by the compiler, with in-place mutation when there is a single owner. No GC, `weak` or cycles. Tasks share no memory.

## Concurrency

No `async` or `await`.

```rose
parallel {
  user = try load("42")
  orders = try loadOrders("42")
}
```

Each line is `name = call` or a call. The block ends when every task has finished, and the names are usable after it. If one fails, the others are cancelled. A task that cannot fail needs no `try`.

## Functions that fail, and running at once

A function type says what it may fail with: `(Text) => User fails LoadError`. An anonymous function takes that error from the context, or from what its body propagates. `map`, `filter`, `find`, `any`, `all`, `count`, `reduce` and `sortBy` fail with what their function fails with.

`items.parallelMap(function)` is `map` with the calls running at once, at most 32 of them. It keeps the order, and the first failure cancels the rest.

```rose
users = try ids.parallelMap(id => try load(id))
```

## Modules and packages

```rose
import std.http        // standard library
import app.users       // this project, from the root
import stripe          // dependency
```

A package keeps its code in `source/`. An application starts at `source/main.rose`; a library is imported by its name through `source/index.rose`.

A file is a module, it is used through its prefix, and `public` marks what it exposes. There are no `*` imports, relative paths, re-exports or default imports.

```toml
# roseline.toml
[dependencies]
stripe = { git = "https://github.com/someone/stripe-rose", version = "2.1.0", allow = ["network:api.stripe.com"] }
```

```bash
roseline add github.com/someone/stripe-rose@2.1.0
```

A provider name can replace its host: `github/someone/stripe-rose`. The same works in `git =`.

| Shorthand | Host |
|---|---|
| `github/` | `github.com` |
| `gitlab/` | `gitlab.com` |
| `bitbucket/` | `bitbucket.org` |
| `codeberg/` | `codeberg.org` |
| `sourcehut/` | `git.sr.ht` |
| `gitea/` | `gitea.com` |
| `gitee/` | `gitee.com` |
| `huggingface/` | `huggingface.co` |

Any other host or URL is written in full.

`add` downloads the package, shows the permissions it asks for, records it in `roseline.toml` and pins its hash in `roseline.lock`. `check` and `build` download what is missing and verify the hash. Packages are stored once in `~/.cache/roseline/`, read-only; there is no `rose_modules`.

There is no registry, by design: dependencies come from Git repositories. Each package has a single version and there are no install scripts. A dependency cannot exceed its `allow`.

## Documentation and tests

`///` with Markdown, without tags. Its examples are compiled.

```rose
test "an unknown user gives NotFound" uses network("api.example.com") {
  expect load("0") fails NotFound
}

test "adds" {
  expect add(a: 1, b: 2) == 3
}
```

`expect` takes a condition, or a call followed by `fails Variant`.

## Toolchain

One binary: `roseline new | add | check | test | run | build | format | doc | explain | hooks`.

`check` does not use LLVM and accepts `--json` and `--fix`. There is no separate linter.

A diagnostic points at every line involved, says why the rule exists, and draws the change that solves it. `--fix` applies only changes that are certainly right; guesses such as "did you mean" are shown and never applied. `--json` carries the same, with `safe` on each fix. `roseline explain <code>` gives the rule behind a kind of error.

In a project, `check` is incremental: a module is rechecked when its source or the signatures of what it imports change. `--full` checks everything.

## Statements and operators

```rose
if n > 10 {
  ...
} else if n > 5 {
  ...
} else {
  ...
}
for item in list { ... }
for i in range(0, n) { ... }           // 0 to n - 1
while n > 0 { ... }
```

Also `break`, `continue`, `return`, `match` and `parallel`. `_ = expression` discards a result; leaving it unused is an error.

`/` between integers discards the remainder. Numbers of different types do not mix: convert with `Decimal(x)`, `Float(x)` or `Integer(x)`.

Operators: `+ - * / %` (and unary `-`), `== != < <= > >=`, `&& || !`. Text is joined with interpolation (`"{a}{b}"`), not with `+`. Parameters are not mutable: `mutable copy = parameter`.

Conversions: `Text(x)`, `Integer(x)`, `Decimal(x)`, `Float(x)`. A nominal type is wrapped and unwrapped the same way: `UserId("1")`, `Text(id)`. A literal adapts to the expected type by itself.

## Standard library

Without import: `print(value)` (permission `console`), which shows any value, and `range(start, end)`, without `end`.

A `Decimal` shows without trailing zeros (`3.00` is `3`, `0.30` is `0.3`). A list shows as `[1, 2]`.

`length` is a property; everything else is called with parentheses.

### `Text`

`length`, `contains(part)`, `indexOf(part): Integer?`, `startsWith(prefix)`, `endsWith(suffix)`, `split(separator): List<Text>`, `trim()`, `repeat(times)`, `toUpperCase()`, `toLowerCase()`, `replace(from, to)`, `slice(from, to)`, `toInteger(): Integer?`, `toDecimal(): Decimal?`, `toFloat(): Float?`, `json<T>(): T fails JsonError`.

### `List<T>`

Change a `mutable` variable: `push(item)`, `pop(): T?` (removes and returns the last one), `list[i] = item`.

Return something new and leave the list alone:

| Method | Result |
|---|---|
| `list[i]` | `T`, stops the program if out of range |
| `get(i)` | `T?` |
| `contains(item)`, `indexOf(item)` | `Boolean`, `Integer?` |
| `join(separator)` | `Text`, for `List<Text>` |
| `slice(from, to)`, `reverse()` | `List<T>` |
| `sort()` | `List<T>`, numbers and texts, ascending |
| `sortBy(item => key)` | `List<T>`, ascending by key, stable |
| `map(item => value)`, `filter(item => condition)` | a new list |
| `find(item => condition)` | `T?` |
| `any(f)`, `all(f)`, `count(f)` | `Boolean`, `Boolean`, `Integer` |
| `reduce(initial: start, combine: (total, item) => next)` | the last `total` |

### `Map<K, V>`

`map[key] = value` adds or replaces. `map[key]` is `V` and stops the program if the key is missing; `get(key)` is `V?`. Also `has(key)`, `keys()`, `values()` (both in insertion order), `remove(key)`, `length`.

### Modules

| Call | Result | Permission |
|---|---|---|
| `files.read(path)` | `Text fails FileError` | `files` |
| `files.write(path: p, content: c)` | nothing, `fails FileError` | `files` |
| `files.remove(path)` | nothing, `fails FileError` | `files` |
| `files.exists(path)`, `files.list(path)` | `Boolean`, `List<Text> fails FileError` | `files` |
| `http.get(url)`, `http.post(url: u, body: b)` | `HttpResponse fails HttpError` | `network` |
| `http.request(method:, url:, body:, headers:, timeout:)` | `HttpResponse fails HttpError` | `network` |
| `http.serve(address:, port:, handler:)` | nothing, `fails HttpError` | `listen` |
| `http.reply(status: s, body: b)` | `HttpReply` | |
| `json.encode(value)` | `Text`, fields in declaration order | |
| `environment.get(name)` | `Text?` | `environment` |
| `process.run(program: p, arguments: list)` | `ProcessResult fails ProcessError` (`status`, `output`, `errors`) | `process` |
| `process.arguments()`, `process.exit(status)` | `List<Text>`, ends the program | `process` |
| `process.readLine()` | `Text?` | `console` |
| `clock.now()`, `clock.sleep(milliseconds)` | `Integer` (milliseconds), nothing | `clock` |
| `random.integer(minimum, maximum)` | `Integer`, both included | `random` |
| `math.absolute(x)`, `math.minimum(a, b)`, `math.maximum(a, b)` | the same number type | |
| `math.squareRoot(x)`, `math.power(base: b, exponent: e)` | `Float` | |
| `math.floor(x)`, `math.ceiling(x)`, `math.round(x)` | `Integer` from a `Float` | |

Each needs its `import std.<module>`. A call that returns nothing and can fail is written `try files.write(...)` on its own line.

Library errors: `HttpError { status, message }`, `JsonError { message }`, `FileError { path, message }`, `ProcessError { message }`.

## Not in this version

`interface`, FFI, dates and time zones, TLS (in the server and for `net`), hashes and cryptography, databases, LSP.

## Known limits

- `Decimal` keeps 6 decimal places and reaches about ±9.2 trillion.
- `parallel` cancels cooperatively: network, files, processes and `clock.sleep` are interrupted; a pure computation loop is not.
- `toUpperCase` and `toLowerCase` only change ASCII letters.
- Recursion that is too deep ends the program with a message.
- Source nested more than 500 levels is rejected.
- `files` reaches any path and `process` can run anything: those two permissions are not fine-grained.
