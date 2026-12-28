# Rose

A language compiled to native binaries and designed for agents. Files end in `.rose`; the compiler is **Roseline** (written in Rust, using LLVM).

Status: implemented in Roseline 0.9.0. What does not exist yet is listed in [Not in this version](#not-in-this-version).

## Principles

1. Familiar wins: a model should get it right the first time.
2. Whatever can fail or touch the system is visible in the signature.
3. One way to do each thing.
4. Every compiler error says how to fix it.

## Values

```rose
name = "Rose"          // does not change
mutable total = 0      // changes
total = total + 1
```

- There is no `let`, `var` or `const`.
- An unused variable is an error. A name from an outer scope cannot be redeclared.
- Value semantics: assigning or passing a value behaves like copying it.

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
match try load("42") {
  user: User      => print(user.email)
  NotFound(id)    => print("not found: {id}")
  Network(status) => print("HTTP {status}")
}
```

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

The block ends when every task has finished. If one fails, the others are cancelled.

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
```

## Toolchain

One binary: `roseline new | add | check | test | run | build | format | doc | hooks`.

`check` does not use LLVM and accepts `--json` and `--fix`. There is no separate linter.

In a project, `check` is incremental: a module is rechecked when its source or the signatures of what it imports change. `--full` checks everything.

## Statements and operators

`if`/`else`, `for x in list`, `for i in range(0, n)`, `while`, `break`, `continue`, `return`, `match`, `parallel`. `_ = expression` discards a result; leaving it unused is an error.

Operators: `+ - * / %`, `== != < <= > >=`, `&& || !`. Text is joined with interpolation (`"{a}{b}"`), not with `+`. Parameters are not mutable: `mutable copy = parameter`.

Conversions: `Text(x)`, `Integer(x)`, `Decimal(x)`, `Float(x)`. A nominal type is wrapped and unwrapped the same way: `UserId("1")`, `Text(id)`. A literal adapts to the expected type by itself.

## Standard library

Without import: `print` (permission `console`), `range`.

| Type | Members |
|---|---|
| `Text` | `length`, `contains`, `indexOf`, `startsWith`, `endsWith`, `split`, `trim`, `repeat`, `toUpperCase`, `toLowerCase`, `replace`, `slice`, `toInteger`, `toDecimal`, `toFloat`, `json<T>()` |
| `List<T>` | `length`, `[i]`, `get`, `contains`, `indexOf`, `join`, `push`, `pop`, `slice`, `reverse`, `sort`, `sortBy`, `map`, `filter`, `find`, `any`, `all`, `count`, `reduce` |
| `Map<K, V>` | `length`, `[k]`, `get`, `has`, `keys`, `values`, `remove` |

| Module | Functions | Permission |
|---|---|---|
| `std.http` | `get`, `post`, `request` | `network` |
| `std.http` | `serve` | `listen` |
| `std.http` | `reply` | |
| `std.json` | `encode` (and `.json<T>()` on text, requests and responses) | |
| `std.files` | `read`, `write`, `exists`, `remove`, `list` | `files` |
| `std.environment` | `get` | `environment` |
| `std.process` | `run`, `arguments`, `exit` | `process` |
| `std.process` | `readLine` | `console` |
| `std.clock` | `now`, `sleep` | `clock` |
| `std.random` | `integer` | `random` |
| `std.math` | `absolute`, `minimum`, `maximum`, `squareRoot`, `power`, `floor`, `ceiling`, `round` | |

## HTTP

```rose
response = try http.request(
  method: "PUT",
  url: "https://api.example.com/users/1",
  body: json.encode(user),
  headers: headers,
  timeout: 5000,
)
```

The timeout is in milliseconds. A response has `status`, `body` and `headers` (names in lower case).

```rose
match try http.serve(address: "127.0.0.1", port: 8080, handler: request => http.reply(status: 200, body: request.path)) {
  _ => print("stopped")
  error: HttpError => print(error.message)
}
```

- A request has `method`, `path`, `query`, `headers` and `body`; a reply has `status`, `headers` and `body`.
- One thread per connection, at most 64 at once, one request per connection.
- Limits: 64 KiB of headers, 10 MiB of body, 30 seconds to send a request. `Transfer-Encoding` is rejected.
- There is no TLS: put a proxy in front. A panic in a handler stops the whole server.

Library errors: `HttpError { status, message }`, `JsonError { message }`, `FileError { path, message }`, `ProcessError { message }`.

## Not in this version

`interface`, FFI, anonymous functions that fail, dates and time zones, TLS in the server, LSP.

## Known limits

- `Decimal` keeps 6 decimal places and reaches about ±9.2 trillion.
- `parallel` cancels cooperatively: network, files, processes and `clock.sleep` are interrupted; a pure computation loop is not.
- `toUpperCase` and `toLowerCase` only change ASCII letters.
- Very deep recursion exhausts the stack and the program ends without a message.
