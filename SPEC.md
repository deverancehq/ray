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
function main() fails files.Error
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
- An unused variable is an error, unless its name starts with `_`. A name from an outer scope cannot be redeclared.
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
- There are no classes, `struct`, `null` or macros, and no overloading but by the type a method works on.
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

Two functions of a file may share a name when their first parameters are different types declared there, so that each type can have its own `area`. It is the only overloading: the first argument says which one is called, and as a value it has to be chosen with a lambda.

A method on a number, such as `5.clamp(lowest: 0, highest: 3)`, is a function of `math`; numbers also have `toString()`, and the conversions `toDecimal()`, `toFloat()` and `toInteger()`.

## Interfaces

```rose
interface Shape {
  /// The surface it covers.
  area(self): Integer
}

type Square { side: Integer } is Shape

function area(square: Square): Integer {
  return square.side * square.side
}

shapes: List<Shape> = [Square(side: 2)]
```

A type says what it is with `is`, after its declaration; several go separated by commas. Each method is a function in the file of the type, whose first parameter is that type and whose others, result and error match the method's. It may fail less and use fewer permissions, never more: a caller through the interface only sees what the interface says.

In text and JSON a value of an interface is the value inside it, and it cannot be read back from JSON. A value of an interface is one of the types that declare it, and `value.method()` calls the right one, directly and without tables. `<T: Shape>` bounds a type parameter the same way.

A generic type may be one, and an interface may have type parameters of its own:

```rose
interface Collection<T> {
  item(self, index: Integer): T?
}

type Buffer<T> { items: List<T> } is Collection<T>

function item<T>(buffer: Buffer<T>, index: Integer): T? {
  return buffer.items.get(index)
}

words: Collection<Text> = Buffer(items: ["a"])
```

## Records and variants

```rose
item = Item(name: "pen", price: 1.50)  // every field, by name when two share a type
shape = Circle(radius: 2)
tree = Leaf                            // a variant without fields has no parentheses
print(item.name)
cheaper = item.with(price: 1.00)       // a copy where those fields change
```

A field may have a default, a plain value, which a construction may leave out:

```rose
type Style { padding: Integer = 0, color: Text = "black" }
style = Style(color: "red")
```

Reading JSON, a field that is missing takes its default. A `null` that is written stays `none`.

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
- A parameter may have a default, `port: Integer = 443`: a plain value, as a constant is. A call may leave it out.
- A function that gives nothing back has no `: Type`. As a function type it is written `() => Unit`.
- Arguments must be named when two parameters share a type, except pairs with only one possible order (`start, end`, `from, to`, `minimum, maximum`).
- Blocks always use `{}`. No `;`.

A `mutable` parameter is the caller's own variable, not a copy. The call says so too:

```rose
function spawn(mutable world: World, name: Text) { ... }

mutable world = World(names: [])
spawn(mutable world, name: "Player")
world.spawn("Enemy")                    // before the dot, `mutable` is not written
```

- Only a `mutable` variable of exactly that type can be lent: not a field, an element or a value.
- One call cannot lend the same variable twice, and a task of `parallel` cannot lend at all.
- Other copies of the value are not touched.
- A function with `mutable` parameters is only called directly: it is not a value, and interface methods cannot have them.
- What was already changed stays changed if the function fails.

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
  error: files.Error => print(error.message)
}
```

`or` also gives an optional what stands in for `none`, or says how to leave:

```rose
name = user.nickname or "Unknown"
user = find(id) or fail NotFound(id: id)
port = arguments.get(0) or return
```

The right side runs only when there is no value. After `try call()`, `or` is about the error, so write `(try call()) or ...` to mean the value.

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

`if` with `else` is a value too:

```rose
color = if active { "blue" } else { "gray" }
```

## Lists and blocks

Inside `[...]`, `if` and `for` add as many items as they give:

```rose
items = [header, if subtitle != "" { Label(subtitle) }, for name in names { Label(name) }]
```

A block after a call is its `children`: a field or a last parameter of type `List<T>`. Each value written in it, also inside `if`, `for` and `match`, is one of them, and a call that gives nothing is just run. There is no block in the condition of `if`, `while`, `for` or `match`: write the call in parentheses there.

```rose
return Column(gap: 8) {
  Label("Cart")
  for item in items {
    Row(item: item)
  }
  if items.length == 0 {
    Label("empty")
  }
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
- `files("data")` limits to a file or a directory and all below it, relative to where the program runs; `process("git")` to one program, written exactly. What is written in the call is checked at compile time, the rest when it runs, after following links and `..`; a refusal stops the program.
- A limited program is not a sandbox: what it runs can do anything it is able to.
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

Tasks never outlive their block, so nothing runs that nobody waits for. They talk through channels:

```rose
import channels { Channel, channel }

jobs: Channel<Job> = channel(4)     // holds up to 4 before `send` waits
parallel {
  produce(jobs)                     // jobs.send(job) ... jobs.close()
  consume(jobs)                     // for job in jobs { ... }
}
```

A task waiting on a channel is woken when another task of its group fails. Sending on a closed channel, or every task waiting at once, stops the program. A value cannot hold a channel that could receive it: that cycle would never be freed.

## Functions that fail, and running at once

A function type says what it may fail with: `(Text) => User fails LoadError`. An anonymous function takes that error from the context, or from what its body propagates. `map`, `filter`, `find`, `any`, `all`, `count`, `reduce` and `sortBy` fail with what their function fails with.

`items.parallelMap(function)` is `map` with the calls running at once, at most 32 of them. It keeps the order, and the first failure cancels the rest.

```rose
users = try ids.parallelMap(id => try load(id))
```

## Modules and packages

```rose
import http                          // a library of Rose, used as `http.get`
import source.users { User, greet }  // names of source/users.rose, used alone
import source.users                  // the module, used as `users.greet`
import stripe                        // dependency
```

A package keeps its code in `source/`. An application starts at `source/main.rose`; a library is imported by its name through `source/index.rose`.

A file is a module and `public` marks what it exposes. It is imported either whole, and used through its prefix, or name by name with braces, and used without one; a variant is listed on its own, as `Admin`. A listed name that is not used is an error, and two of the same name cannot be imported: take one of the modules whole. There are no `*` imports, aliases, relative paths, re-exports or default imports.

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

`///` with Markdown, without tags. Its examples are compiled. It goes above a declaration, and above each parameter, field or variant that needs its own explanation; editors show it in hover and in signature help.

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

One binary: `roseline new | add | check | test | run | build | format | doc | explain | hooks | lsp`. `test --only <name>` runs one test.

`run` and `test` build with debug information: `gdb` and `lldb` stop at lines of `.rose` files, step through them, show the call stack and print locals (numbers, booleans and texts; other values as addresses). `build` leaves it out.

`check` does not use LLVM and accepts `--json` and `--fix`. There is no separate linter.

A diagnostic points at every line involved, says why the rule exists, and draws the change that solves it. `--fix` applies only changes that are certainly right; guesses such as "did you mean" are shown and never applied. `--json` carries the same, with `safe` on each fix. `roseline explain <code>` gives the rule behind a kind of error.

In a project, `check` is incremental: a module is rechecked when its source or the signatures of what it imports change. `--full` checks everything.

## Editors

`roseline lsp` is the language server, over standard input and output:

- Errors as you type, with quick fixes, "fix all" and organised imports.
- Hover with documentation and a link to the type, signature help, hints for inferred types, argument names and what a long block closes.
- Definition, type definition, references, highlights, symbols, call hierarchy. What the language itself gives leads to a file that describes it.
- Completion of names, members, types, `match` cases, imports (adding them when needed), permissions and `value.match`, `.if`, `.for`, `.print`.
- Rename, refused when it would break the program; moving a file updates its imports.
- Extract into variable, constant or function; inline a variable; move a declaration to its own file; add a type, the missing arguments or a function that does not exist yet.
- Semantic highlighting, folding, growing the selection, lenses to run a test, formatting.

There is no "go to implementation" or type hierarchy of their own yet, and Rose has no inheritance. The VS Code extension is in `editors/vscode`.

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
for key, value in map { ... }          // in insertion order
for job in jobs { ... }                // a channel, until it is closed and empty
while n > 0 { ... }
```

Also `break`, `continue`, `return`, `match` and `parallel`. `_ = expression` discards a result; leaving it unused is an error.

`/` between integers discards the remainder. Numbers of different types do not mix: convert with `Decimal(x)`, `Float(x)` or `Integer(x)`.

Operators: `+ - * / %` (and unary `-`), `== != < <= > >=`, `and or not`. Text is joined with interpolation (`"{a}{b}"`), not with `+`. A parameter changes only if declared `mutable`.

Conversions: `Text(x)`, `Integer(x)`, `Decimal(x)`, `Float(x)`. A nominal type is wrapped and unwrapped the same way: `UserId("1")`, `Text(id)`. A literal adapts to the expected type by itself.

## Standard library

Without import: `print(value)` (permission `console`), which shows any value, and `range(start, end)`, without `end`.

A `Decimal` shows without trailing zeros (`3.00` is `3`, `0.30` is `0.3`). A list shows as `[1, 2]`.

`length` is a property; everything else is called with parentheses.

### `Text`

`length`, `contains(part)`, `indexOf(part): Integer?`, `startsWith(prefix)`, `endsWith(suffix)`, `split(separator): List<Text>`, `trim()`, `repeat(times)`, `toUpperCase()`, `toLowerCase()`, `replace(from, to)`, `slice(from, to)`, `toInteger(): Integer?`, `toDecimal(): Decimal?`, `toFloat(): Float?`, `json<T>(): T fails json.Error`.

Patterns are those of PCRE2 (the system's `libpcre2-8`): `matches(pattern)`, `firstMatch(pattern): List<Text>?` (the match, then its groups), `allMatches(pattern)`, `replaceMatches(pattern:, replacement:)` with `$1`. In a literal, `\\` is written for `\` and `\{` for `{`. A wrong pattern stops the program.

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

A key is any value that can be compared: numbers other than `Float`, texts, booleans, lists, and records and unions of those. `map[key] = value` adds or replaces. `map[key]` is `V` and stops the program if the key is missing; `get(key)` is `V?`. Also `has(key)`, `keys()`, `values()` (both in insertion order), `remove(key)`, `length`.

### `Set<T>`

Distinct values, in the order they were added; `T` is what can be a `Map` key. `{}` is an empty one where a `Set` is expected. `add(item)` and `remove(item)` change a variable; also `has(item)`, `items()`, `length` and `for item in set`. In JSON it is an array.

```rose
mutable seen: Set<Text> = {}
seen.add("a")
```

### Libraries

The libraries are written in Rose and imported by their bare name, such as `import files`. Their names are taken: no package may use them. Methods of `Text` and `Bytes` need no import. `roseline doc <name>` prints the signatures and documentation of one.

| Library | Functions | Permission |
|---|---|---|
| `files` | `read`, `readBytes`, `write(path:, content:)`, `writeBytes`, `append`, `copy(from:, to:)`, `exists`, `isDirectory`, `list`, `createDirectory`, `remove` | `files` |
| `paths` | `join(first:, second:)`, `name`, `parent`, `extension`, `isAbsolute` | |
| `http` | `get(url)`, `post(url:, body:)`, `request(method:, url:, body:, headers:, timeout:)` | `network` |
| `http` | `serve(address:, port:, handler:)` | `listen` |
| `http` | `serveSecure(address:, port:, certificate:, key:, handler:)` | `listen`, `files` |
| `http` | `reply(status:, body:)`, `jsonReply(status:, value:)` | |
| `net` | `connect(host:, port:, timeout:)`, `secure(...)` (TLS); on a connection `send`, `receive`, `close` | `network` to open |
| `json` | `encode(value)`; reading is `text.json<T>()` | |
| `time` | `now`, `sleep(duration)` | `clock` |
| `time` | `seconds`, `hours`, `days`...; `add`, `subtract`, `between`; `calendar`, `calendarIn(instant:, zone:)`, `fromCalendar`, `offset`; `format`, `parse` | |
| `math` | `minimum`, `maximum`, `clamp`, `absolute`, `sum(values:, start:)`, `pi`, `squareRoot`, `power`, `logarithm`, `exponential`, `sine`, `cosine`, `tangent`, `floor`, `ceiling`, `round` | |
| `bits` | `both`, `either`, `differ`, `invert`, `shiftLeft`, `shiftRight` | |
| `text` | on any text: `padStart(width:, fill:)`, `padEnd`, `lines`, `isEmpty`, `capitalize` | |
| `bytes` | `of`, `fromList`, `fromHex`; on bytes: `length`, `at`, `slice`, `join`, `toText`, `toHex` | |
| `crypto` | `sha256`, `sha512`, `hmacSha256(key:, data:)`, `equal(first:, second:)` | |
| `crypto` | `randomBytes(count)` | `random` |
| `crypto` | `signingKeys()`, `exchangeKeys()` | `random` |
| `crypto` | `sign(data:, privateKey:)`, `verify(data:, signature:, publicKey:)` (Ed25519); `sharedSecret(privateKey:, publicKey:)` (X25519) | |
| `crypto` | `signWithPem(data:, privateKey:)`, `verifyWithPem(data:, signature:, publicKey:)`: RSA or ECDSA with SHA-256 | |
| `channels` | `channel(capacity)`; `send`, `receive`, `close` | |
| `websockets` | `connect(url, timeout:)`; on a socket `send`, `receive`, `close` | `network` to open |
| `websockets` | `accept(request, handler)`, the reply of an `http.serve` handler | |
| `sqlite` | `open(path)`; `execute`, `executeWith`, `query`, `queryWith` | `files` to open |
| `postgres` | `connect(...)`; `execute`, `executeWith`, `query`, `queryWith` | `network` to open |
| `random` | `integer(minimum:, maximum:)`, `float`, `boolean`, `choose`, `shuffle` | `random` |
| `environment` | `get(name)` | `environment` |
| `process` | `run(program:, arguments:)`, `arguments`, `exit` | `process` |
| `process` | `readLine`, `printError` | `console` |
| `log` | `info`, `warning`, `error`, to standard error | `console` |

A call that returns nothing and can fail is written `try files.write(...)` on its own line. Errors are records of their library (`files.Error { path, message }`, `http.Error { status, message }`, `net.Error`, `json.Error`, `process.Error`, `time.Error`); naming one needs its import. `crypto` and TLS use the system's OpenSSL; `http` uses libcurl.

## Databases

`sqlite` and `postgres` share the same four calls on an open database or connection:

```rose
import sqlite { Database, Error, open }

database = try open("app.db")                                    // uses files
_ = try database.executeWith("insert into users values (:id, :name)", user)
users: List<User> = try database.query("select id, name from users")
names: List<Text> = try database.queryWith("select name from users where id = ?", [1])
```

- `execute(sql)` and `executeWith(sql, values)` give how many rows changed; `query(sql)` and `queryWith(sql, values)` give a `List<T>`.
- Values are never pasted into the statement. A record or a map fills `:name`; a list fills `?` in SQLite and `$1`, `$2` in PostgreSQL.
- A record row takes the columns named like its fields; any other `T` takes the only column. `T?` accepts `NULL`, a variant without fields is stored as its name, and a `Decimal` travels as text, without loss.
- `postgres.connect(host:, port:, database:, user:, password:, secure:, timeout:)` (`timeout` in milliseconds, 30000 by default) needs `network` for the host. It speaks SCRAM-SHA-256, and TLS with `secure`. A connection is used by one call at a time.
- A SQLite database reaches only the file it was opened on: `attach` and `vacuum into` are refused. A `numeric` column that SQLite keeps as floating point is read into `Decimal` only when exact to six places.
- SQLite is the system's `libsqlite3`. `transaction(work)` runs a `() => T fails Error` between `begin` and `commit`, with `rollback` when it fails; it is not nested, and no other task may use the connection meanwhile. There is no connection pool.

## Time

```rose
start: time.Instant = time.now()
deadline = start.add(time.hours(2))
written = time.format(deadline)              // 2026-12-28T11:30:00Z
match time.parse("2026-12-28T09:30:00+01:00") {
  moment: time.Instant => print(time.format(moment))
  none => print("not a date")
}
```

An `Instant` has no time zone, and a `Duration` is not an `Instant`, so two dates cannot be added by mistake. A zone is asked for only to read the clock of a place.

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
match http.serve(address: "127.0.0.1", port: 8080, handler: request => http.reply(status: 200, body: request.path)) {
  _ => print("stopped")
  error: http.Error => print(error.message)
}
```

- A request has `method`, `path`, `query`, `headers` and `body`; a reply has `status`, `headers` and `body`.
- One thread per connection, at most 512 at once. A connection stays open for up to 100 requests.
- Limits: 64 KiB of headers, 10 MiB of body, `timeout` to send a request (30000 milliseconds by default). `Transfer-Encoding` is rejected.
- `serveSecure(address:, port:, certificate:, key:, handler:)` is the same over TLS 1.2 or later, with PEM files.
- A panic in a handler answers 500 and the server goes on; what that request had allocated is not given back. Running out of stack still ends the program.

## WebSockets

```rose
function handle(request: http.Request): http.Reply {
  return websockets.accept(request, socket => chat(socket))
}

socket = try websockets.connect("wss://example.com/chat")
try socket.send("hello")
message = (try socket.receive()) or return     // `none` once either side has closed
```

- The server side is an `http.serve` or `serveSecure` connection: the handler of `accept` runs on it and it closes when nothing holds the socket. It counts among the 512 while that handler runs.
- Messages are text, up to 10 MiB. Pings are answered while receiving. Binary messages are refused.
- `receive` waits without limit. A server that stops ends the sockets it accepted.
- A browser lets any page open a socket: check `request.headers.get("origin")` before `accept` when the connection carries a user's session.

## Bytes and TCP

```rose
connection = try net.connect(host: "localhost", port: 6379, timeout: 1000)
try connection.send(bytes.of("PING\r\n"))
reply = try connection.receive(64)
print(reply.toText())
```

A `net.Connection` closes by itself when nothing holds it; `close()` closes it earlier. `net.secure` encrypts with TLS and checks the certificate. Opening a connection needs `network` for that host; whoever receives a connection can use it.

## Bounded generics

`<T: Number>` can be added and subtracted; `<T: Ordered>` (numbers and texts) can be compared with `<`.

```rose
function largest<T: Ordered>(values: List<T>): T? { ... }
```


## Not in this version

FFI, database connection pools, certificates of your own for a PostgreSQL server.

## Known limits

- `Decimal` keeps 6 decimal places and reaches about ±9.2 trillion.
- `parallel` cancels cooperatively: network, files, processes and `clock.sleep` are interrupted; a pure computation loop is not.
- `toUpperCase` and `toLowerCase` only change ASCII letters.
- Recursion that is too deep ends the program with a message.
- Source nested more than 500 levels is rejected.
- Limited `files` is checked just before the file is opened: another process could swap a link in between.
