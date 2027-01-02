# Ray

A language compiled to native binaries and designed for agents. Files end in `.ray`; the toolchain is **Rayline** (written in Rust, using LLVM).

Status: implemented in Rayline. What does not exist yet is listed in [Not in this version](#not-in-this-version).

## Principles

1. Familiar wins: a model should get it right the first time.
2. Whatever can fail or touch the system is visible in the signature.
3. One way to do each thing.
4. Every compiler error says how to fix it.

## Programs

A program starts at `function main()`, without parameters or result. It may declare `fails` and `uses`, and an error that leaves it stops the program.

```ray
function main() fails files.Error
  uses console, files
{
  ...
}
```

The order is always: parameters, `: Result`, `fails Error`, `uses permission, permission`. A function without a result omits `: Result`. `return` is explicit. There are only `import`, `type`, `function` and `test` at the top level. Comments are `//`.

Keywords may name functions, fields and members after a dot: `function fail(...)` and `console.error(...)` are names, while `fail Variant` keeps its meaning as a statement.

## Values

```ray
name = "Ray"          // does not change
mutable total = 0      // changes
total = total + 1
```

- There is no `let`, `var` or `const`.
- An unused variable is an error, unless its name starts with `_`. A name from an outer scope cannot be redeclared.
- Value semantics: assigning or passing a value behaves like copying it.

## Literals

```ray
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

```ray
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
- A variant with fields cannot be called `Text`, `Integer`, `Decimal`, `Float` or `Map`.
- Overflow of `Integer` or `Decimal` and division by zero stop the program, naming the file and line.
- Polymorphism is unions with `match`.

A value that may be missing is `User?` and its absence is `none`. Check it with `match` before using it:

```ray
match find(id) {
  user: User => console.write(user.email)
  none       => console.write("not there")
}
```

A nominal number or text may add a condition every value holds:

```ray
type Month = Integer where self >= 1 and self <= 12

june: Month = 6                     // a literal is judged when compiling
next = Month(Integer(june) + 1)     // `Month?`
```

The condition sees only `self`: it declares no permissions and cannot fail. `Month(x)` gives `Month?`. A literal that does not hold it is an error, and so is one that cannot be judged when compiling. Compiling judges an Integer, Decimal, Float or Text literal (a text without interpolation) against a condition made of `self`, number and text literals, unary `-`, comparisons, `and`, `or`, `not`, `.length` of a text, and `+`, `-`, `%` on integers; a call such as `startsWith` is judged only when the program runs. JSON and database values are checked when read. Arithmetic gives the plain number, and a refined type is not a `Number` for a generic.

## Constants

```ray
notFound = 404
public origin: Point = Point(x: 0, y: 0)
```

A name outside every function is a constant: literals, records, variants, operators and other constants, without calls. There are no global variables.

## Methods

A public function whose first parameter is a type of its own module can be called with a dot. It is the same function:

```ray
public function area(shape: Shape): Integer { ... }

area(shape)
shape.area()
```

Two functions of a file may share a name when their first parameters are different types declared there, so that each type can have its own `area`. It is the only overloading: the first argument says which one is called, and as a value it has to be chosen with a lambda.

A method on a number, such as `5.clamp(lowest: 0, highest: 3)`, is a function of `math`. Numbers also have `toString()`; one numeric type becomes another only with `Integer(x)`, `Decimal(x)` and `Float(x)`.

## Interfaces

```ray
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

```ray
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

```ray
item = Item(name: "pen", price: 1.50)  // every field, by name when two share a type
shape = Circle(radius: 2)
tree = Leaf                            // a variant without fields has no parentheses
console.write(item.name)
cheaper = item.with(price: 1.00)       // a copy where those fields change
```

A field may have a default, a plain value, which a construction may leave out:

```ray
type Style { padding: Integer = 0, color: Text = "black" }
style = Style(color: "red")
```

Reading JSON, a field that is missing takes its default. A `null` that is written stays `none`.

Patterns take variant fields by position, with any name; `_` ignores one.

```ray
match shape {
  Circle(radius) => console.write(radius)
  Rectangle(width, _) => console.write(width)
  _ => {}
}
match value {
  number: Integer => console.write(number)     // binds the value of a `T?` or of a success
  none => console.write("missing")
}
```

In JSON a variant is `{"kind":"Circle","radius":2}`. When no variant of a union has fields, one is written as its name, `"Red"`, as in a database; `{"kind":"Red"}` is read too.

A match arm is one statement or a `{ ... }` block.

## Functions

```ray
function load(id: UserId): User fails LoadError
  uses network("api.example.com")
{
  ...
}
```

- Types are required in the signature and inferred inside.
- A parameter may have a default, `port: Integer = 443`: a plain value, as a constant is, or a lambda. A call may leave it out.
- A function that gives nothing back has no `: Type`. As a function type it is written `() => Unit`.
- Arguments must be named when two parameters share a type, except pairs with only one possible order (`start, end`, `from, to`, `minimum, maximum`) and parameters whose shared type is a bare type parameter: `function best<T: Ordered>(a: T, b: T)` is called `best(1, 2)`.
- Blocks always use `{}`. No `;`.

A `mutable` parameter is the caller's own variable, not a copy. The call says so too:

```ray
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

```ray
fail NotFound(id: id)                                    // fail
user = try load(id)                                      // propagate
response = try http.get(url)
  or error => fail Network(status: error.status)         // convert
data = try files.read(path) or fail Missing(path: path)  // convert, ignoring the error
```

The name after `or` is the error. A plain value instead of a fallible call's result still names it, as `or _ => value`; `a or b` alone is for a value that may be `none`.

```ray
match load("42") {
  user: User      => console.write(user.email)
  NotFound(id)    => console.write("not found: {id}")
  Network(status) => console.write("HTTP {status}")
}
```

A `match` on a fallible call handles its success and its errors, without `try`. When the error is a record, one arm takes it by type:

```ray
match files.read("notes.txt") {
  text: Text => console.write(text)
  error: files.Error => console.write(error.message)
}
```

After `or`, `name =>` takes the error and says what happens instead: one statement or a `{ ... }` block, as a `match` arm. It leaves (`return`, `fail`, `break`, `continue`), or it gives a value of the type of the call. On a call without a value it may just end.

```ray
change = body.json<Change>() or error => return badRequest(error.message)
port = read(path) or error => 8080
row = read(line) or error => {
  log.warn(error.message)
  continue
}
save(items) or error => console.error(error.message)
```

A function has one error type; for more than one, declare a union and write `fails` with its name.

A call that never comes back, such as `process.exit(1)`, may stand where a value of any type is wanted.

`or` also gives an optional what stands in for `none`, or says how to leave:

```ray
name = user.nickname or "Unknown"
user = find(id) or fail NotFound(id: id)
port = arguments.get(0) or return
```

The right side runs only when there is no value. After `try call()`, `or` is about the error, so write `(try call()) or ...` to mean the value.

`try` applies to the call alone, so `try count() > 0` compares its result. It always means "propagate": `match try find(id) { ... }` propagates the error and matches the value that is left.

`match` is exhaustive.

## `match` as a value

The last expression of each arm is its result. An arm may also `return`, `fail`, `break` or `continue`.

```ray
area = match shape {
  Circle(radius) => 3 * radius * radius
  Square(side) => side * side
}
```

`if` with `else` is a value too:

```ray
color = if active { "blue" } else { "gray" }
```

## Lists and blocks

Inside `[...]`, `if` and `for` add as many items as they give:

```ray
items = [header, if subtitle != "" { Label(subtitle) }, for name in names { Label(name) }]
```

A block after a call is its `children`: a field or a last parameter of type `List<T>`. Each value written in it, also inside `if`, `for` and `match`, is one of them, and a call that gives nothing is just run. There is no block in the condition of `if`, `while`, `for` or `match`: write the call in parentheses there.

```ray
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

```ray
numbers.map(n => n * 10)
handler: (Integer, Integer) => Integer = (a, b) => a + b
build = (name: Text) => {
  return "hi {name}"
}
```

- A function type is written `(A, B) => C`. A named function is also a value.
- Parameter types come from the context, or are written.
- They capture by value: captured variables are read-only inside.
- A `mutable` variable that a function captured cannot change while that function is still to be used: it would see the old value, so that is an error. A function is kept when a variable holds it, directly or inside a list, record or other value; one used up by a call that gives no function back, as in `items.map(x => x + total)`, does not count. Reading plain fields or the length of what holds it is not using it. A function handed to a call that keeps it without giving it back or changing an argument, such as a channel `send`, is not followed.
- Their permissions are charged to the function that writes them, which is where the value is created.

## Generics

```ray
type Tree<T> = Leaf | Node(value: T, left: Tree<T>, right: Tree<T>)

function first<T>(items: List<T>): T? {
  ...
}
```

Type arguments are inferred. A generic function is checked once, where `T` supports only what every type does (copying, `==`, showing it), and compiled once per set of types.

## Describing records

`reflect.fields<T>()` gives the fields of a record, written out when compiling:

```ray
import reflect

type Serve {
  /// Port to listen on.
  port: Integer = 8080,
}

for field in reflect.fields<Serve>() {
  console.write("--{field.name} <{field.kind}>  {field.help}")
}
```

A `reflect.Field` has `name`, `kind` (the type as declared), `base` (what it is made of), `optional`, `required`, `default: Text?` (literal ones) and `help` (its `///`). `T` is a record, also inside a generic function, where `text.json<T>()` builds one. Nothing is looked up at run time, and there is no way to call or change things by name.

Type arguments are inferred. They are written, as in `reflect.fields<Serve>()` or `load<User>(path)`, only when no parameter of the function says what they are.

## Permissions

`uses` declares what a function may touch. Without `uses`, nothing.

The list is fixed: `console`, `files`, `network` (outgoing), `listen` (accepting connections), `environment`, `process`, `clock`, `random`, `ffi`.

- A caller must declare the permissions of what it calls.
- `files("data")` limits to a file or a directory and all below it, relative to where the program runs; `process("git")` to one program, written exactly. What is written in the call is checked at compile time, the rest when it runs, after following links and `..`; a refusal stops the program.
- A limited program is not a sandbox: what it runs can do anything it is able to.
- `network("host")` is checked at compile time when the URL is known, and at run time when it is dynamic.
- `network("unix:/run/app.sock")` limits to one Unix socket, by its path exactly as written: nothing below it, no links followed, and case counts. A host and a socket path never stand for each other.
- `ffi` permits calls to C libraries, pointers and `import ffi`. FFI bypasses Ray's memory safety and dependencies need `ffi` in their `allow` list.

## Foreign functions

A `foreign function` declares a C symbol; callers need `uses ffi`, and `rayline audit` lists it like any other permission.

```ray
foreign function strlen(text: Text): Integer from "c"
foreign function strerror(code: Integer): Text from "c" as "strerror"
```

- `from` names a system library (`"c"`, `"m"`, ...), or a path to a shared or static library (`"./libfoo.so"`). `from address` is described under [Loading at run time](#loading-at-run-time).
- `as` optionally overrides the C symbol name; otherwise the Ray name is used.
- Foreign functions cannot be generic or fail; handle errors with return values.
- Calls are not checked against the library: a wrong declaration corrupts memory. Libraries are not sandboxed.

### C types

These names exist only in `foreign` declarations. Ray code computes with `Integer` and `Float`.

| C boundary | C | In Ray |
| --- | --- | --- |
| `Signed8` to `Signed64`, `Unsigned8` to `Unsigned64` | `int8_t` to `uint64_t` | `Integer` |
| `Integer` | `int64_t` | `Integer` |
| `Float32`, `Float` | `float`, `double` | `Float` |
| `Boolean` | `int64_t`, 0 or 1 | `Boolean` |
| `Text` | `const char *`, UTF-8 | `Text` |
| `Pointer<T>`, `Pointer<T>?` | `T *`, never or possibly `NULL` | `Pointer<T>` |
| `Address` | `void *` | `Address` |

A value that does not fit its C type stops the program; so does an unsigned value from C above the largest `Integer`, a `Text` with a zero byte, and a null or non-UTF-8 string where `Text` is expected. `Float32` rounds to the nearest representable number and stops only when the value is out of range. A C constant such as `UINT64_MAX` is passed by declaring `Signed64` and passing `-1`.

### Structs

```ray
foreign type Point { x: Signed32, y: Signed32 }
foreign type Shape { kind: Unsigned8, corners: Array<Point, 3>, next: Address? }
foreign type Display
```

- A `foreign type` parameter passes a pointer. `Value<Vector>` passes the struct itself, and a `foreign type` result returns one by value. `clang` builds the calls, so the ABI is the target's.
- `...` marks where C takes a variable number of arguments: `foreign function formatted(mutable to: Bytes, size: Unsigned64, format: Text, ..., value: Signed32): Signed32 from "c" as "snprintf"`. Declare one function for each list of types. After `...`, numbers are at least 32 bits and floats are `Float`. It does not mix with structs by value.
- A `foreign type` written as variants is a C union, one variant with one field for each member: `foreign type Clear = Color(channels: Array<Float32, 4>) | Depth(values: Array<Signed32, 2>)`. Ray writes the variant it holds. C memory cannot say which member it has, so a union is never read: `cast` the pointer to the member's type.
- A `Text` field is a `const char *`. Passed to C, it lives as long as the call. Written with `pointer.write`, the copy belongs to C memory and Ray does not free it.
- A `foreign type` with fields is laid out as C lays it out (System V, x86-64 and AArch64), with its alignment and padding. Fields are numbers, `Boolean`, `Text`, pointers, other `foreign type`s and `Array<T, count>`, which Ray sees as a `List<T>` that must have exactly `count` items.
- In Ray it is an ordinary record: built, read and copied with `.with`. It is copied to C memory and back at the boundary.
- One without fields is opaque: only `Pointer<Display>` can be written.

### Parameters

- A `foreign type` is passed as a pointer to a temporary copy, and `T?` as `NULL` when `none`. Structs are never passed or returned by value.
- `Bytes` passes its bytes without a copy; `List<T>` and `List<Text>` pass a temporary C array.
- `count: Unsigned64 = data.length` takes the number of bytes or items of another parameter. Callers do not pass it.
- `mutable name: T` gives C the address of the variable: an out parameter, or one C reads and changes. `T` is a number, `Boolean`, a pointer, a `foreign type`, `Bytes` (written in place) or a `List<T>` other than `List<Text>` (C cannot change its length). The caller writes `mutable` before the variable.
- Results are `Unit`, numbers, `Boolean`, `Text`, `Text?` or pointers. Returned strings are copied, and Ray does not free them.

### Pointers

`Pointer<T>` leads to a number, `Boolean`, a pointer or a `foreign type`. `ffi.allocate<T>(count)` gives zeroed memory for `count` values (1 when left out).

- `read()` copies the value out, `write(value)` copies one in, `at(index)` is the pointer `index` values further on, and `free()` gives memory back to C's `free`. All need `ffi`.
- `pointer.cast<T>()` is the same address as a `Pointer<T>`, and `address()` gives it as an `Address`. As in C, nothing checks what is there.
- `Address` and pointers to opaque types have only `free()`, `cast` and `address`.
- Nothing tracks what a pointer leads to: using it after `free()`, freeing it twice or reaching past its end is as unsafe as in C.

### Callbacks

A parameter written as a function type is a C function pointer. It takes exactly one `UserData`, where C passes the caller's pointer back, and the foreign function takes that pointer as a `UserData` parameter; several callbacks pair with several `UserData` parameters in order. Ray fills both and passes a function without it:

```ray
foreign function each(count: Signed32, visit: (Signed32, UserData) => Signed32, data: UserData) from "./libeach.so"

each(3, index => index * 2)
```

- Callback parameters are numbers, `Boolean`, `Text`, `Text?`, pointers and `UserData`; results are `Unit`, numbers, `Boolean` or a pointer that is never null.
- A callback written this way lasts as long as the call. For one C keeps, write the parameter `Retained<(Unsigned32, UserData) => Unit>`, make a value with `registration = ffi.retain(function)`, pass it, and call `registration.release()` once C can no longer call it.
- C may call it only on the thread that registered it. A call from any other thread, including one Ray did not create, stops the program before any Ray code runs; so does a call or a release after the release.
- `ffi.callback<F>()` is the C function of a signature, as an `Address` for a struct field or a parameter. When `F` takes a `UserData`, it runs the registration whose `registration.address()` C passes there. Without one, give it the function to run, as in `ffi.callback<(Signed32) => Signed32>(double)`: it captures nothing and stays registered.
- A panic inside a callback ends the program: it cannot unwind through C. A task is not cancelled while a callback runs.

### Loading at run time

`ffi.symbol(library:, name:)` opens a shared library and gives `Address?`, `none` when it has no such symbol, and fails with `ffi.Error` when the library cannot be loaded. Libraries stay loaded. A function declared `from address` calls its first parameter with the rest:

```ray
foreign function absolute(address: Address, value: Signed32): Signed32 from address
```

## Memory

Invisible: reference counting inserted by the compiler, with in-place mutation when there is a single owner. No GC, `weak` or cycles. Tasks share no memory, other than through the [`memory`](#shared-memory) library.

## Concurrency

No `async` or `await`.

```ray
parallel {
  user = try load("42")
  orders = try loadOrders("42")
}
```

Each line is `name = call` or a call. The block ends when every task has finished, and the names are usable after it. If one fails, the others are cancelled. A task that cannot fail needs no `try`.

Tasks never outlive their block, so nothing runs that nobody waits for. They talk through channels:

```ray
import channels { Channel, channel }

jobs: Channel<Job> = channel(4)     // holds up to 4 before `send` waits
parallel {
  produce(jobs)                     // jobs.send(job) ... jobs.close()
  consume(jobs)                     // for job in jobs { ... }
}
```

`jobs.receive(timeout: 500)` waits at most that many milliseconds and gives `none` when nothing arrived; `jobs.closed()` is true once the channel is closed and empty, which tells the two apart.

`network.wait(connections, timeout: 16)` waits on several connections and a timer at once. It does not wait on channels: a task reads each source and sends what arrives into a shared channel.

A task waiting on a channel is woken when another task of its group fails. Sending on a closed channel, or every task waiting at once, stops the program. A value cannot hold a channel that could receive it: that cycle would never be freed.

## State

Anonymous functions capture by value. What several of them change lives in a `State<T>`:

```ray
import state

count = state.of(0)
button(onClick: () => count.set(count.get() + 1))
```

Copies of a state are the same state. `T` is data only: no function, and no state, channel or other resource, so nothing can hold itself. A state belongs to the task that made it; using it from another stops the program.

## Functions that fail, and running at once

A function type says what it may fail with: `(Text) => User fails LoadError`. An anonymous function takes that error from the context, or from what its body propagates. `map`, `filter`, `find`, `any`, `all`, `count`, `reduce` and `sortBy` fail with what their function fails with.

`items.parallelMap(function)` is `map` with the calls running at once, at most 32 of them. It keeps the order, and the first failure cancels the rest.

```ray
users = try ids.parallelMap(id => try load(id))
```

## Modules and packages

```ray
import http                          // a library of Ray, used as `http.get`
import source.users { User, greet }  // names of source/users.ray, used alone
import source.users                  // the module, used as `users.greet`
import stripe                        // dependency
```

A package keeps its code in `source/`. An application starts at `source/main.ray`; a library is imported by its name through `source/index.ray`.

A file is a module and `public` marks what it exposes. A `///` block at the top of the file, followed by a blank line, documents the module; editors show it wherever the module is named. It is imported either whole, and used through its prefix, or name by name with braces, and used without one; a variant is listed on its own, as `Admin`. A listed name that is not used is an error, and two of the same name cannot be imported: take one of the modules whole. There are no `*` imports, aliases, relative paths, re-exports or default imports.

```toml
# rayline.toml
[dependencies]
stripe = { git = "https://github.com/someone/stripe-ray", version = "2.1.0", allow = ["network:api.stripe.com"] }
```

```bash
rayline add github.com/someone/stripe-ray@2.1.0
```

A provider name can replace its host: `github/someone/stripe-ray`. The same works in `git =`.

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

`add` downloads the package, shows the permissions it asks for, records it in `rayline.toml` and pins its hash in `rayline.lock`. `check` and `build` download what is missing and verify the hash. Packages are stored once in `~/.cache/rayline/`, read-only; there is no `ray_modules`.

A dependency may also be a folder, `{ path = "../shared" }`, instead of `git`. One inside a downloaded package cannot point outside it.

A published version is a Git tag of the repository: `v1.2.0` or `1.2.0`, and `name@1.2.0` for a member of a monorepo.

`remove name` takes a dependency out. `outdated` lists what has newer tags; `update [name]` moves to the newest version with the same first non-zero number, and `--latest` to the newest of all, saying which permissions a new version adds. `list` shows what each package uses and `why name` who brings it in.

`vendor` copies every downloaded package into `vendor/`, beside `rayline.lock`. Committed, it builds without the repositories; each copy is still checked against its hash.

A build holds one version of each package. When two are asked for, the error names who asks for each, and the root may settle it:

```toml
[overrides]
"github.com/someone/stripe-ray" = "2.1.0"
```

### Workspaces

Several packages of one repository, with one `rayline.lock` at the root:

```toml
[workspace]
members = ["apps/*", "packages/*", "!packages/old"]

[workspace.dependencies]
stripe = { git = "github/someone/stripe-ray", version = "2.1.0" }
```

A member writes `stripe = { workspace = true }` to take the shared one, and `util = { workspace = true }` for the member called `util`; `allow` stays in each member. `rayline add util` writes the second. `*` stands for part of one folder name.

Commands at the root take every member. Elsewhere, `-r` runs one in every member and `--filter` in some: `name`, `a*`, `name...` (and what it uses), `...name` (and who uses it), `!name`. Members run after the ones they use.

A member published by itself takes with it what the workspace gave it: its references are written out in the downloaded copy.

### Metadata and the catalog

A package describes itself. Beside `name` and `version`, `[package]` takes `description`, `license`, `authors`, `repository` and `deprecated`, all optional:

```toml
[package]
name = "media"
version = "0.1.0"
description = "Audio and video playback."
license = "MIT"
authors = ["Someone"]
repository = "https://github.com/someone/media"
deprecated = "use github.com/someone/other"   # only when it applies
```

The catalog is a Git repository whose `catalog.toml` gives packages short names. It holds no versions and no descriptions: those are read from the package at its newest tag.

```toml
[packages]
media = "github.com/someone/media"
json = "github.com/someone/tools#json"   # a member of a monorepo

[deprecated]
json = "no longer maintained"            # when the author cannot say it
```

`rayline add media` takes the newest tag, or `add media@0.1.0` that one, and writes the repository to `rayline.toml`, so a build never asks the catalog. `search [term]` lists the packages whose name or description has the term. A deprecated package is said to be so by both. A name of the workspace comes before one of the catalog. The catalog is `github.com/deverancehq/catalog`; `RAYLINE_CATALOG` names another repository.

There is no registry, by design: dependencies come from Git repositories. Each package has a single version and there are no install scripts. A dependency cannot exceed its `allow`.

## Documentation and tests

`///` with Markdown, without tags. Its examples are compiled. It goes above a declaration, and above each parameter, field or variant that needs its own explanation; editors show it in hover and in signature help.

```ray
test "an unknown user gives NotFound" uses network("api.example.com") {
  expect load("0") fails NotFound
}

test "adds" {
  expect add(a: 1, b: 2) == 3
}
```

`expect` takes a condition, or a call followed by `fails Variant`.

### Test files

`tests/` mirrors `source/`, and neither name can be changed:

| Module | Its tests |
|---|---|
| `source/cart.ray` | `tests/cart.test.ray` |
| `source/shop/price.ray` | `tests/shop/price.test.ray` |

Tests are written only there: a `test` block in `source/` is an error, as is a `.ray` file under `tests/` that is not `<path>.test.ray` for an existing `source/<path>.ray`, or a `.test.ray` under `source/`. A module need not have tests, and the examples of its documentation stay with it. A test file is part of the module it mirrors: it sees everything that module declares and imports, private or not, without importing it, and adds its own imports and helpers. Other modules it imports as any module does, and nothing can import a test file. Nothing in it reaches a built program, and the tests of a dependency are not compiled. Each package of a workspace has its own `source/` and `tests/`.

`rayline test` runs every test. With a path it runs only some: a module or folder of `source/` runs its mirror in `tests/`, and a file or folder of `tests/` runs itself. A path that does not exist or has no tests is an error.

A single file outside a project has no `tests/`: its tests are written in it.

### Suites

```ray
suite "cart" with time.fixed(time.Instant(0)) uses files {
  test "adds" {
    expect total([1, 2]) == 3
  }
}
```

A suite gives its name, substitutes and permissions to its tests, which are called `cart: adds`. Suites hold only tests and are not nested. `--only cart` runs all of one.

### When a test fails

The report points at the line and shows what the parts of a comparison were; `a and b` is checked one at a time, and the failing one is marked:

```
FAIL   cart: adds
       error: `expect` failed
         --> tests/cart.test.ray:14:3
          |
       14 |   expect total([1, 2]) == 4
          |   ^^^^^^^^^^^^^^^^^^^^^^^^^
          = `total([1, 2])` is 3
```

A test with parameters that fails is tried again with small values, and shows the smallest failing case it found. A test that runs for more than 60 seconds ends the run, naming it; `--timeout n` changes the limit and 0 removes it.

### Substitutes

The header of a test may put substitutes in place of what it would touch:

```ray
test "an unknown user" with http.fake([http.fakeReply(url: "*", status: 404)]), time.fixed(time.Instant(0)) {
  expect load("0") fails NotFound
}
```

| Substitute | Effect |
|---|---|
| `http.fake(replies)` | requests take the first `http.fakeReply` matching method and URL; other connections and datagrams sent stop the test |
| `time.fixed(at)` | the clock starts at `at`; only `sleep` moves it, without waiting |
| `random.seeded(seed)` | the same values for the same seed; `crypto` stays random |
| `environment.fake(values)` | the only variables there are |
| `files.temporary(contents)` | the test runs in a new directory with those files; only relative paths inside it work |

Each allows the whole test the permission it stands in for. Nothing else may call them, so a built program cannot be given substitutes.

### Generated values

A test with parameters runs 100 times, stopping at the first failure and printing its values. Each case puts its substitutes in place again:

```ray
test "reversing twice changes nothing" (values: List<Integer>) {
  expect values.reverse().reverse() == values
}
```

Parameters are whatever can be read from JSON, and refined types keep their condition. The values are the same every run; `rayline test --seed n` gives others.

## Benchmarks

```ray
benchmark "sorting a thousand" {
  items = shuffled(1000)
  expect items.sort().length == 1000
}
```

A `benchmark` is written as a test is: a name, with substitutes and permissions if it needs them, alone or in a `suite`, in any `.ray` file. `source/cart.bench.ray` is part of the module `cart` and sees all of it, and `rayline bench` on it, on `source/cart.ray` or on `tests/cart.test.ray` runs the module's benchmarks. It takes no parameters. `benchmark` is a word only before a name in quotes. `rayline test` never runs benchmarks, and nothing of them reaches a built program.

`rayline bench [file] [--only name]... [--timeout s]` builds optimised and runs them one after another. The body is run in groups long enough to time (10 ms), and groups are sampled for about a second, at least 5 and at most 100 times. Reported per run of the body: median, minimum and mean. Everything in the body is timed, setup included. The optimiser may remove work whose result is never used, so check the result with `expect`; with constant inputs it may still compute part of it at build time. A failed `expect` or a panic fails that benchmark and the others go on. The 60 second limit covers all the runs of one benchmark.

## Coverage

`rayline test --coverage` runs every selected test, without the caches, in an unoptimised build that marks each line as it runs, and lists the lines that did not. It counts lines of the project's own source that begin a statement, in every function whether or not a test reaches it; test and benchmark blocks and files, dependencies outside the workspace and the libraries of Ray are left out. A generic function that nothing calls counts as one line, its declaration. `break`, `continue` and a `return` without a value are not counted, and an expression over several lines is one line: this is line coverage, not branch coverage. With a path, only the modules it stands for are reported. A run that is cut short, by a timeout or a crash, writes no coverage.

## Profiling

`rayline profile [file] [-- args]` builds the program optimised, with its line numbers, runs it under Linux `perf`, and reports where the CPU time went: by function, `self` (the Ray function was the innermost one) and `total` (it was on the stack), by line, and by the functions of the C runtime and libraries underneath. Time in the runtime is charged to the Ray line that called it. Calls inlined by the optimiser keep their name and line.

It samples 997 times a second of CPU time in user code, so waiting and time in the kernel do not show, and a short run has too few samples to mean much. Each sample carries 8 KB of stack: in deeper recursion `total` misses the outer callers. It needs `perf` and `kernel.perf_event_paranoid` at most 2; containers often forbid it, and the command then says why without running the program. The samples stay in `build/profile/<name>.perf.data` for `perf report`; they hold pieces of the program's stack memory.

## Toolchain

One binary: `rayline new | add | search | remove | update | outdated | vendor | clean | task | list | why | check | audit | test | bench | profile | run | build | format | doc | guide | show | explain | hooks | lsp`. `new project <name>` (or `new <name>`) creates a program, `source/main.ray`; `new package <name>` a library, `source/index.ray`; both with its test file in `tests/`. `task <name> [args]` runs `tasks/<name>.ray`, a program with its own `main` that imports the project's modules (`import source.users`) and declares what it `uses`; it runs from the project's directory, and `task` alone lists them. Only the project's own tasks can be run, never a dependency's. `clean` removes the project's build output, `build/`, never sources, downloads or the shared cache. `guide [topic]` prints a short card of the language; `show name [--callers]` prints a declaration with its body and who uses it. `test` selects affected tests automatically by content cones, `--only <name>` (repeatable) runs selected tests, `--all` and `--all-reaching` run every test, and `--no-cache` disables verdict caching.

`audit [--json]` reports declared and required permissions, dynamic permission targets and differences with package allowances, for the program and for the tasks in `tasks/` (at a workspace root, every member's). `check --strict` adds warnings for unused parameters and `_`-named locals. `build --explain-cost` prints the static copy plan and `run --cost` reports the number of copies measured at run time. Builds cache verified artifacts, source fingerprints, full and stripped parsed ASTs, module interfaces and a per-recipe shard manifest, emit reachable functions only, and compile changed functions per shard through a content-addressed IR/object cache; body-only edits reuse unchanged shards and `check` loads stripped ASTs for unchanged modules. `--self-profile-json` reports phase timings and `RAYLINE_NO_CACHE=1` bypasses caches.

Test verdicts live in `build/test-cache`. A test is cacheable only when it declares no `uses` permission, no `with` substitutes and its AST contains no `parallel`; its SHA-256 key covers the test name and ordinal, module identity, the compilation recipe, `ray_source::BUILD_ID` and the full content hash of its module plus every module reachable through imports. Only passes are stored, and verdicts from older content states are kept so reverting an edit is a cache hit; failures are never cached and remove the current verdict. Cached tests are reported as `cached`, all-cached runs do not compile or execute a binary, and impure tests always run. `--only` tests always execute, `--all`/`--all-reaching` ignore cached verdicts but refresh passes unless `--no-cache` or `RAYLINE_NO_CACHE=1` is set. Runtime filtering uses `RAY_TEST_FILTER_FILE` with binary-framed names; cached human output inserts `ok     <name> (cached)` lines and a `cached` summary count while otherwise preserving runtime output.

`RAY_PARALLEL_LIMIT` bounds concurrent workers (32 by default).

`run` and `test` build with debug information: `gdb` and `lldb` stop at lines of `.ray` files, step through them, show the call stack and print locals. Numbers, booleans and texts are read as they are; records, variants, lists, maps, sets, optionals, decimals and bytes are shown as `console.write` writes them, by a script kept in Ray's source as `crates/codegen/src/ray_debug.py`. The binary carries it for `gdb`, which loads it once the project is trusted (`add-auto-load-safe-path <project>` in `~/.config/gdb/gdbinit`; `gdb` says so when it declines). In `lldb`, load that file from a checkout of Ray with `command script import` (experimental: the tests only cover `gdb`). A value moved elsewhere or not yet set shows as `<unset>`. `build` leaves all of it out.

`check` does not use LLVM and accepts `--json`, `--fix`, `--full` and `--strict`. There is no separate linter.

`check`, `audit`, `test`, `bench`, `profile`, `build`, `run`, `format`, `doc`, `show`, `list`, `why`, `outdated`, `search` and `task` without a name accept `--json` and print one JSON object with `ok` and `diagnostics`, even on failure; a command that cannot do its work adds `error`. `test` adds per-test `status` (`passed`, `failed` or `cached`) and `message`, plus optional `executed`/`cached` counts, and with `--coverage` adds `coverage` with `lines`, `covered`, `percent` and per file its `path` and `uncovered` line numbers; `bench` adds `benchmarks`, each with `name`, `status`, `message` and, when it passed, `median_ns`, `min_ns`, `mean_ns`, `iterations` (runs in a sample) and `samples`; `profile` adds `profile` (`samples`, `cpu_seconds`, `functions`, `lines` and `runtime`, the 30 largest of each, and `data`), `exitCode`, `stdout` and `stderr`; `build` adds `output`, and `run` adds `exitCode`, `stdout` and `stderr`. `format` adds `formatted`, or `unformatted` with `--check`; `doc` and `show` add `declarations`, `list` adds `packages`, `why` adds `chains`, `outdated` adds `outdated` and `held`, `search` adds `packages`, each with `name`, `source`, `version`, `description` and `deprecated`, and `task` adds `tasks`, each with its `name` and `doc`. The listing shows the `///` lines of each task's `main`.

A diagnostic points at every line involved, says why the rule exists, and draws the change that solves it. `--fix` applies only changes that are certainly right; guesses such as "did you mean" are shown and never applied. `--json` carries the same, with `safe` on each fix. `rayline explain <code>` gives the rule behind a kind of error.

In a project, `check` is incremental: a module is rechecked when its source or the signatures of what it imports change. `--full` checks everything.

## Format

`rayline format` has one style and no options. A line over 100 columns is broken: lists, arguments, parameters and records one per line; a chain of two or more calls one call per line; `and`/`or` conditions with the word leading each line. What you break yourself stays broken. Imports are sorted as libraries of Ray, then dependencies, then `source.`, unless comments sit among them. Texts are never split. It writes nothing if the result would not mean the same.

## Editors

`rayline lsp` is the language server, over standard input and output:

- Errors as you type, with quick fixes, "fix all" and organised imports.
- Hover with documentation and a link to the type, signature help, hints for inferred types, argument names and what a long block closes.
- Definition, type definition, references, highlights, symbols, call hierarchy. What the language itself gives leads to a file that describes it.
- Implementations of an interface (its types) and of its methods (their functions), and the type hierarchy between interfaces and types.
- Completion of names, members, types, `match` cases, imports (adding them when needed), permissions and `value.match`, `.if`, `.for`.
- Rename, refused when it would break the program; moving a file updates its imports.
- Extract into variable, constant or function; inline a variable; move a declaration to its own file; add a type, the missing arguments or a function that does not exist yet.
- Semantic highlighting, folding, growing the selection, lenses to run a test, formatting.

Ray has no inheritance. The VS Code extension is in `editors/vscode`.

## Statements and operators

```ray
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
for character in text { ... }          // each one as a text, as `text.split("")`
for i, character in text { ... }       // with its position
while n > 0 { ... }
```

Also `break`, `continue`, `return`, `match` and `parallel`. `_ = expression` discards a result; leaving it unused is an error.

`/` between integers discards the remainder. Numbers of different types do not mix: convert with `Decimal(x)`, `Float(x)` or `Integer(x)`.

Operators: `+ - * / %` (and unary `-`), `== != < <= > >=`, `and or not`. Text is joined with interpolation (`"{a}{b}"`), not with `+`. A parameter changes only if declared `mutable`.

Conversions: `Text(x)`, `Integer(x)`, `Decimal(x)`, `Float(x)`. A nominal type is wrapped and unwrapped the same way: `UserId("1")`, `Text(id)`. A literal adapts to the expected type by itself.

## Standard library

Without import: `range(start, end)`, without `end`. `console` is a library imported like any other: `import console`.

`console.write(value)` writes a line on standard output, `console.warn(value)` writes a line on standard error after `warning: `, and `console.error(value)` writes a line on standard error after `error: ` and continues executing. `console.readLine()` reads one line of standard input and returns `Text?`. They all need permission `console` and show any value as text.

A `Decimal` shows without trailing zeros (`3.00` is `3`, `0.30` is `0.3`). A list shows as `[1, 2]`.

`length` is a property; everything else is called with parentheses.

### `Text`

`length`, `contains(part)`, `indexOf(part): Integer?`, `startsWith(prefix)`, `endsWith(suffix)`, `split(separator): List<Text>`, `trim()`, `repeat(times)`, `toUpperCase()`, `toLowerCase()`, `replace(from, to)`, `slice(from, to)`, `toInteger(): Integer?`, `toDecimal(): Decimal?`, `toFloat(): Float?`, `removePrefix(prefix)`, `removeSuffix(suffix)`, `toBytes()`, `json<T>(): T fails json.Error`.

`toUpperCase` and `toLowerCase` use Unicode's one-to-one mappings, without rules of any language: `ß` stays `ß`. They come from the system's `C.UTF-8` locale, which text beyond ASCII needs.

Patterns are those of PCRE2 (the system's `libpcre2-8`): `matches(pattern)`, `firstMatch(pattern): List<Text>?` (the match, then its groups), `allMatches(pattern)`, `replaceMatches(pattern:, replacement:)` with `$1`. In a literal, `\\` is written for `\` and `\{` for `{`. A wrong pattern stops the program.

### `List<T>`

Change a `mutable` variable: `push(item)`, `pop(): T?` (removes and returns the last one), `insert(i, item)`, `removeAt(i)`, `clear()`, `list[i] = item`. `insert` and `removeAt` stop the program outside the list.

`list.length` and `list.empty` are properties. `for i, item in list` gives each position too.

Return something new and leave the list alone:

| Method | Result |
|---|---|
| `list[i]` | `T`, stops the program if out of range |
| `get(i)`, `first()`, `last()` | `T?` |
| `list + other` | a new list with both |
| `findIndex(f)` | `Integer?` |
| `sum()` | of a list of numbers |
| `min()`, `max()` | `T?`, numbers and texts |
| `sortDescending()` | `List<T>` |
| `flatten()`, `flatMap(f)`, `unique()` | a new list |
| `groupBy(f)` | `Map<K, List<T>>` |
| `partition(f)` | `matching` and `rest`, two lists |
| `zip(other)` | a list of `first` and `second`, as long as the shorter one |
| `chunk(size)` | `List<List<T>>` |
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

A key is any value that can be compared: numbers other than `Float`, texts, booleans, lists, and records and unions of those. `map[key] = value` adds or replaces. `map[key]` is `V` and stops the program if the key is missing; `get(key)` is `V?`. Also `has(key)`, `keys()`, `values()` (both in insertion order), `remove(key)`, `clear()`, `merge(other)` (a new map; `other` wins), `length`, `empty`.

### `Set<T>`

Distinct values, in the order they were added; `T` is what can be a `Map` key. `{"a", "b"}` is a set of both, and `{}` is an empty one where a `Set` is expected. `add(item)`, `remove(item)` and `clear()` change a variable; also `has(item)`, `items()`, `length`, `empty` and `for item in set`. `union(other)`, `intersection(other)` and `difference(other)` give a new set; `subset(other)` says whether all of it is in `other`. In JSON it is an array.

```ray
mutable seen: Set<Text> = {}
seen.add("a")
```

### Libraries

The libraries are written in Ray and imported by their bare name, such as `import files`. Their names are taken: no package may use them. Methods of `Text` and `Bytes` need no import. `rayline doc <name>` prints the signatures and documentation of one.

| Library | Functions | Permission |
|---|---|---|
| `console` | `write(value)`, `warn(value)`, `error(value)`, `readLine(): Text?` | `console` |
| `files` | `read`, `readBytes`, `write(path:, content:)`, `writeBytes`, `append`, `copy(from:, to:)`, `exists`, `isDirectory`, `list`, `createDirectory`, `remove` | `files` |
| `files` | `open`, `create`, `openAppend`, `openUpdate`; on a `File` `readChunk`, `readLine`, `writeChunk`, `writeLine`, `seek`, `position`, `size`, `close`; see [Files by parts](#files-by-parts) | `files` to open |
| `process` | `run(program:, arguments:)`, `arguments()`, `exit(status)` | `process` |
| `process` | `start(program:, arguments:)`; on a `Child` see [Live processes](#live-processes) | `process` to start |
| `terminal` | `raw()`, `size()`; on a `RawMode` `readKey`, `close`; see [Raw terminal](#raw-terminal) | `console` |
| `reflect` | `fields<T>()` | |
| `paths` | `join(first:, second:)`, `name`, `parent`, `extension`, `isAbsolute` | |
| `http` | `get(url)`, `post(url:, body:)`, `request(method:, url:, body:, headers:, timeout:, limit:)` | `network` |
| `http` | `open(method:, url:, headers:, timeout:)`; on a stream `send`, `response`, `receive`, `receiveEvent`, `close`; see [HTTP](#http) | `network` to open |
| `http` | `serve(address:, port:, handler:)` | `listen` |
| `http` | `serveSecure(address:, port:, certificate:, key:, handler:)` | `listen`, `files` |
| `http` | `reply(status:, body:)`, `jsonReply(status:, value:)`, `stream(status:, headers:, write:)`, `events(write)`, `write`, `writeEvent`, `receivePart` | |
| `network` | `connect(host:, port:, timeout:)`, `secure(...)` (TLS), `connectUnix(path)`; on a connection `send`, `receive`, `close` | `network` to open |
| `network` | `listen(address:, port:)`, `udpBind(address:, port:)`; `accept`, `port`, `close` | `listen` to open |
| `network` | `listenUnix(path)` | `listen`, `network` |
| `network` | `udp()`; `sendTo(data, host:, port:)`, `receiveFrom(limit:)` | `network` to send |
| `network` | `wait(connections, timeout = 30000)`: the indices of those with something to receive, empty when the time runs out | |
| `network` | on a Unix connection `sendWithDescriptors(data, descriptors)`, `receiveWithDescriptors(limit)`; see [Shared memory](#shared-memory) | |
| `memory` | `create(size)`, `map(descriptor)`; `read`, `write`, `size`, `writable`, `descriptor`, `close` | |
| `compression` | `compress(data, level:)`, `decompress(data, limit:)` (gzip) | |
| `json` | `encode(value)`; reading is `text.json<T>()`; `Value` for JSON of any shape | |
| `time` | `now`, `sleep(duration)` | `clock` |
| `time` | `seconds`, `hours`, `days`...; `add`, `subtract`, `between`; `calendar`, `calendarIn(instant:, zone:)`, `fromCalendar`, `offset`; `format`, `parse` | |
| `math` | `minimum`, `maximum`, `clamp`, `absolute`, `sum(values:, start:)`, `pi`, `squareRoot`, `power`, `logarithm`, `exponential`, `sine`, `cosine`, `tangent`, `floor`, `ceiling`, `round` | |
| `bits` | `both`, `either`, `differ`, `invert`, `shiftLeft`, `shiftRight` | |
| `text` | on any text: `padStart(width:, fill:)`, `padEnd`, `lines`, `isEmpty`, `capitalize`, `removePrefix`, `removeSuffix`, `toBytes` | |
| `bytes` | `of`, `fromList`, `fromHex`, `zeroed(size)`; on bytes: `length`, `at`, `slice`, `join`, `toText`, `toHex`; see [Buffers](#buffers) | |
| `ffi` | `allocate<T>(count)`, `retain(function)`, `symbol(library:, name:): Address?`; see [Foreign functions](#foreign-functions) | `ffi` |
| `crypto` | `sha256`, `sha512`, `hmacSha256(key:, data:)`, `equal(first:, second:)` | |
| `crypto` | `randomBytes(count)` | `random` |
| `crypto` | `signingKeys()`, `exchangeKeys()` | `random` |
| `crypto` | `sign(data:, privateKey:)`, `verify(data:, signature:, publicKey:)` (Ed25519); `sharedSecret(privateKey:, publicKey:)` (X25519) | |
| `crypto` | `signWithPem(data:, privateKey:)`, `verifyWithPem(data:, signature:, publicKey:)`: RSA or ECDSA with SHA-256 | |
| `channels` | `channel(capacity)`; `send`, `receive(timeout:)`, `close`, `closed` | |
| `state` | `of(value)`; `get`, `set`; see [State](#state) | |
| `websockets` | `connect(url, timeout:)`; on a socket `send`, `sendBytes`, `receive`, `close` | `network` to open |
| `websockets` | `accept(request, handler)`, the reply of an `http.serve` handler | |
| `sqlite` | `open(path)`; `execute`, `executeWith`, `query`, `queryWith` | `files` to open |
| `postgres` | `connect(...)`, `pool(...)`; `acquire` on a pool; `execute`, `executeWith`, `query`, `queryWith` | `network` to open |
| `random` | `integer(minimum:, maximum:)`, `float`, `boolean`, `choose`, `shuffle` | `random` |
| `environment` | `get(name)` | `environment` |
| `log` | `info` on standard output; `warning` and `error` on standard error | `console` |

A call that returns nothing and can fail is written `try files.write(...)` on its own line. Errors are records of their library (`files.Error { path, message }`, `http.Error { status, message }`, `network.Error`, `json.Error`, `process.Error`, `time.Error`); naming one needs its import. `crypto` and TLS use the system's OpenSSL; `http` uses libcurl; `compression` uses zlib.

## JSON of unknown shape

`json.Value` holds any JSON. It is read with `text.json<json.Value>()`, written with `json.encode`, and may be a field or an item of what is read or written:

```ray
import json

type Value = Null | Flag(value: Boolean) | Numeric(value: Decimal) | String(value: Text)
  | Array(items: List<Value>) | Object(fields: Map<Text, Value>)   // as `json` declares it

match try body.json<json.Value>() {
  Object(fields) => console.write(fields.keys())
  Array(items) => console.write(items.length)
  _ => console.write("a single value")
}
```

A variant is built with its module, as `json.Flag(true)` or `json.Null`. A number is a `Decimal`: one outside its range or with more than 18 places is a `json.Error`. Of two equal keys the last one stays. In a `json.Value?`, `null` is `none`.

## Databases

`sqlite` and `postgres` share the same four calls on an open database or connection. `sqlite.open(path)` needs `uses files`; `sqlite.memory()` is a database that lasts as long as the value and needs no permission.

```ray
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
- `certificateAuthority`, `certificate` and `key` are optional PEM texts, read by the program with its own permissions, and need `secure: true`. `certificateAuthority` is trusted **instead of** the system's authorities; the host name is still checked. `certificate` (which may carry its chain) and `key` go together and are shown to a server that asks for a client certificate, with `password: ""` when it asks for no password. An encrypted key is refused.
- `postgres.pool(...)` takes what `connect` takes and `size` (10 by default, at most 1000), and opens one connection at once. `acquire()` gives a `Connection`, opening one while there are fewer than `size`, and otherwise waits at most `timeout` for one to be free. It goes back when nothing holds it, also when a handler panics. A borrower never sees what the one before left: the pool runs `DISCARD ALL` on the way back, and closes instead a connection that broke or is inside a transaction. One that the server closed while idle is replaced.
- A SQLite database reaches only the file it was opened on: `attach` and `vacuum into` are refused. A `numeric` column that SQLite keeps as floating point is read into `Decimal` only when exact to six places.
- SQLite is the system's `libsqlite3`. `transaction(work)` runs a `() => T fails Error` between `begin` and `commit`, with `rollback` when it fails; it is not nested, and no other task may use the connection meanwhile.

## Time

```ray
start: time.Instant = time.now()
deadline = start.add(time.hours(2))
written = time.format(deadline)              // 2026-12-28T11:30:00Z
match time.parse("2026-12-28T09:30:00+01:00") {
  moment: time.Instant => console.write(time.format(moment))
  none => console.write("not a date")
}
```

An `Instant` has no time zone, and a `Duration` is not an `Instant`, so two dates cannot be added by mistake. A zone is asked for only to read the clock of a place.

## HTTP

```ray
response = try http.request(
  method: "PUT",
  url: "https://api.example.com/users/1",
  body: json.encode(user),
  headers: headers,
  timeout: 5000,
)
```

`headers` is `{}`, `timeout` 30000 and `limit` 33554432 (32 MiB, also for `get` and `post`) unless given. The timeout is in milliseconds. A response has `status`, `body` and `headers` (names in lower case). A body of more than `limit` bytes is an error; `limit` is at most 1 TiB.

```ray
match http.serve(address: "127.0.0.1", port: 8080, handler: request => http.reply(status: 200, body: request.path)) {
  _ => console.write("stopped")
  error: http.Error => console.write(error.message)
}
```

- A request has `method`, `path`, `query`, `headers` and `body`; a reply has `status`, `headers` and `body`. A reply header that is not a valid one, such as a value with a line break, answers 500 instead of being sent.
- `ready: () => ...` runs once the port is open, before the first connection.
- One thread per connection, at most 512 at once. A connection stays open for up to 100 requests.
- Limits: 64 KiB of headers, `limit` bytes of request body (10 MiB by default, at most 1 TiB; more answers 413), `timeout` to send a request (30000 milliseconds by default).
- A request body may be `Transfer-Encoding: chunked`, read strictly: no chunk extensions, never together with `Content-Length`, HTTP/1.1 only. Other codings answer 501. `Expect: 100-continue` is answered.
- `serveSecure(address:, port:, certificate:, key:, handler:)` is the same over TLS 1.2 or later, with PEM files.
- SIGINT or SIGTERM stop `serve` and `serveSecure`: they accept no more, requests in flight have 10 seconds to finish, and the call returns, so the code after it runs. A second signal ends the program at once. Both keep their usual effect when no server is listening, and one that is ignored, as under `nohup`, stays ignored.
- A panic in a handler answers 500 and the server goes on; what it had allocated is released, except inside the tasks of a `parallel` block and the arguments of a library function that stops it. Running out of stack still ends the program.

### Bodies in parts

```ray
stream = try http.open(method: "POST", url: "https://example.com/upload")     // uses network
try stream.send(part)                          // Bytes, as many times as needed
head = try stream.response()                   // status, headers
while true {
  data = (try stream.receive(limit: 65536)) or break
  save(data)
}
```

- A stream sends nothing until it is used. Without `send` it has no request body. `receive` and `receiveEvent` end the request body as `response` does.
- `send` returns once the part has been handed to the connection, and `receive` gives at most `limit` bytes (64 KiB by default, at most 16 MiB) or `none` at the end. Reading pauses when 256 KiB wait, so memory stays bounded whatever arrives; there is no limit on the total, which the program counts. Response headers are at most 64 KiB. A response cut short is an error.
- `timeout` bounds each call while nothing moves, not the whole exchange. A stream that sends a body does not follow redirects.
- `uses network(...)` is checked by `open`; whoever receives a stream can use it. `http.fake` answers streams too.
- `receiveEvent(limit:)` reads [server-sent events](https://html.spec.whatwg.org/multipage/server-sent-events.html) as `http.Event { event, data, id }`: `event` is `"message"` when not named, and `id` is the last one sent. An event of more than `limit` bytes (1 MiB by default) is an error, and one the stream ends in the middle of is dropped. It does not reconnect.

```ray
function handle(request: http.Request): http.Reply {
  return http.events(writer => {
    writer.writeEvent(data: "hello", event: "greeting") or _error => return
  })
}
```

- `http.stream(status:, headers:, write:)` is a reply whose body `write` sends with `writer.write(bytes)`, chunked (to HTTP/1.0 it ends by closing). It must be what the handler returns. The reply ends when `write` returns; a panic in it closes the connection without ending the reply. `events` is `stream` with the headers of server-sent events.
- `write` waits while the client is behind, and fails once it is gone or has taken nothing for 10 seconds. A client that went away is only noticed by writing.
- With `streaming: true`, on `serve` or `serveSecure`, the handler gets a request whose `body` is `""` and reads it with `request.receivePart(limit:)` until `none`, on the thread of the handler and not from a task of `parallel`. `timeout` then bounds each part rather than the request, `limit` still bounds the total, and a connection whose body was not all read closes after the reply.

## WebSockets

```ray
function handle(request: http.Request): http.Reply {
  return websockets.accept(request, socket => chat(socket))
}

socket = try websockets.connect("wss://example.com/chat")
try socket.send("hello")
try socket.sendBytes(bytes.of("raw"))
message = (try socket.receive()) or return     // `none` once either side has closed
match message {
  TextMessage(text) => console.write(text)
  BinaryMessage(data) => console.write(data.length)
}
```

- The server side is an `http.serve` or `serveSecure` connection: the handler of `accept` runs on it and it closes when nothing holds the socket. It counts among the 512 while that handler runs.
- A `websockets.Message` is `TextMessage(text: Text)` or `BinaryMessage(data: Bytes)`, up to 10 MiB. A text message that is not UTF-8 ends the socket with an error. Pings are answered while receiving.
- `receive` waits without limit. A server that stops ends the sockets it accepted.
- A browser lets any page open a socket: check `request.headers.get("origin")` before `accept` when the connection carries a user's session.

## Buffers

`Bytes` on a `mutable` variable can be written. It is still a value: a copy never changes, and the bytes are only duplicated when something else holds them.

```ray
import bytes

mutable pixels = bytes.zeroed(width * height * 4)
pixels.fillUnsigned32(from: 0, to: pixels.length(), value: 4278190080)
pixels.writeUnsigned8(offset: 0, value: 255)
red = pixels.readUnsigned8(0)
```

Offsets count bytes and numbers are little-endian. Values are `Integer` and `Float`.

| Call | |
|---|---|
| `readUnsigned8`, `16`, `32`, `64`; `readSigned8`, `16`, `32`, `64` `(offset)` | `Integer`. An unsigned 64-bit number above the largest `Integer` stops the program |
| `writeUnsigned...`, `writeSigned...` `(offset:, value:)` | a value that does not fit stops the program; nothing is cut off |
| `readFloat32`, `readFloat64` `(offset)`; `writeFloat32`, `writeFloat64` `(offset, value)` | `Float`, rounded to 32 bits by `writeFloat32` |
| `fill(from:, to:, value:)` | one byte over the range |
| `fillUnsigned32(from:, to:, value:)` | a 32-bit value over the range, a multiple of 4 bytes long |
| `copyFrom(source:, from:, to:, offset:)` | `source` from `from` up to `to`, written at `offset` |
| `parallelChunks(size, (chunk, index) => ...)` | the chunks of the buffer, changed at the same time |

Ranges go from `from` up to `to`. Reaching outside the data stops the program, naming the line; unlike `slice`, nothing is clamped.

`parallelChunks` splits the buffer into pieces of `size` bytes, the last one maybe shorter, and runs the function on all of them, on several threads. It is the only function whose parameter is `mutable` without saying so, so it is written at the call, not passed as a name or a variable. The function cannot fail or change the length of its chunk. A chunk is the buffer's own memory, not a copy: no task can reach another's, and what a task changed before stopping the program stays changed. The chunk is copied only when the task sends a value on a channel or starts tasks of its own, so nothing outside the task ever sees the buffer change. Captured variables are the values they had when the call began.

```ray
pixels.parallelChunks(width * 4, (row, y) => {
  row.fillUnsigned32(from: 0, to: row.length(), value: 4278190080 + y % 256)
})
```

Only a variable can be written: to change bytes held in a record or a list, take them into a `mutable` variable and put them back.

## Bytes and TCP

```ray
connection = try network.connect(host: "localhost", port: 6379, timeout: 1000)
try connection.send(bytes.of("PING\r\n"))
reply = try connection.receive(64)
console.write(reply.toText())
```

A `network.Connection` closes by itself when nothing holds it; `close()` closes it earlier. `network.secure` encrypts with TLS and checks the certificate. Opening a connection needs `network` for that host; whoever receives a connection can use it.

### Listening and Unix sockets

```ray
listener = try network.listen(address: "127.0.0.1", port: 6379)     // uses listen
connection = try listener.accept()                              // waits without limit
local = try network.listenUnix("/run/app.sock")                     // uses listen, network
other = try network.connectUnix("/run/app.sock")                    // uses network
```

Both kinds give a `network.Connection`. A `network.Listener` closes when nothing holds it; `close()` wakes whoever waits in `accept`. Port 0 takes a free one, and `port()` says which. `timeout` on a listener bounds each send and receive of what it accepts. A Unix socket file is made with the permissions the process `umask` leaves, and removed when its listener closes; a file left by a server that ended is replaced, and any other file is kept. Paths have at most 107 bytes. There is no TLS server on raw connections.

### UDP

```ray
server = try network.udpBind(address: "127.0.0.1", port: 9000)      // uses listen
client = try network.udp(timeout: 1000)
try client.sendTo(bytes.of("ping"), host: "127.0.0.1", port: 9000)   // uses network
datagram = try server.receiveFrom()                             // data, host, port
```

`sendTo` needs `network` for the host, also to answer `datagram.host`. It looks a name up and prefers its IPv4 address, as nothing says whether a datagram arrived. A socket made by `udp()` receives once it has sent. `receiveFrom(limit:)` takes a datagram of at most `limit` bytes (65535 by default) and fails on a larger one, which is lost.

Waiting in `accept`, `receive` and `receiveFrom` ends when `parallel` cancels the task.

## Shared memory

Linux only. `memory` gives processes the same bytes, and a Unix socket carries the descriptor that names them.

```ray
match memory.create(65536) {                // all zero; fails memory.Error
  frame: memory.SharedMemory => {
    frame.write(0, pixels)                  // copies a Bytes in
    match frame.descriptor() {
      descriptor: network.Descriptor =>
        try connection.sendWithDescriptors("frame".toBytes(), [descriptor])
      error: memory.Error => console.write(error.message)
    }
  }
  error: memory.Error => console.write(error.message)
}

// On the other side:
message = try connection.receiveWithDescriptors(16)
match memory.map(message.descriptors[0]) {  // the whole of it
  frame: memory.SharedMemory => pixel = frame.read(0, 4)   // copies out
  error: memory.Error => console.write(error.message)
}
```

No permission is needed, and no `ffi`: every `read(from, to)` and `write(offset, data)` is checked against the size and stops the program outside it, as with buffers. Both copy, so a `Bytes` never changes on its own. `size()`, `writable()`, `close()` and `descriptor()` are the rest. Memory that the other side does not let be written to is read-only, and writing to it stops the program. `close` unmaps at once, and otherwise the last holder does.

Nothing orders what two sides do. A `read` while the other one writes may give a mix of old and new bytes, so take turns over the socket. Tasks may share a `SharedMemory` too, with the same rule.

Reading past the end of a mapped file kills a process (`SIGBUS`), and whoever holds the descriptor could shorten it at any time. So the size is sealed against shrinking, by `create` and, if the sender did not, by `map`, which the sender then cannot undo. `map` refuses what cannot be sealed: ordinary files, sockets, pipes, a `memfd` made without `MFD_ALLOW_SEALING`, and POSIX `shm_open` objects. `memory.copy(descriptor, limit)` gives the `Bytes` of the last two and of any other file in memory that has no name, such as a Wayland keymap. Huge pages are refused too.

`sendWithDescriptors` passes copies of at most 253 descriptors, and needs at least one byte of data, which they travel with. `receiveWithDescriptors` gives a `network.Message { data, descriptors }`: as on any stream, data may arrive in pieces, and the descriptors come with the piece they were sent with. `receive` closes the ones it meets. Descriptors are closed on `process.run`.

A `network.Descriptor` opens nothing by itself: it can only be mapped, copied, sent on a Unix socket or closed. A program cannot make one from a file or a socket without `ffi`, whose `ffi.descriptor(number)` gives a copy of a descriptor that C holds, and cannot read, write or connect through one it receives, so a peer cannot hand it what its permissions deny.

## Files by parts

`files.read` holds the whole file in memory. A `files.File` reads and writes it by parts.

```ray
log = try files.open("server.log")          // reading; also `create`, `openAppend`, `openUpdate`
mutable line = try log.readLine()           // `none` at the end
while line != none {
  console.write(line or "")
  line = try log.readLine()
}
log.close()
```

`readChunk(limit)` gives up to `limit` bytes (64 KiB by default, at most 64 MiB), which may be fewer before the end, and `none` at the end. `readLine(limit)` gives a UTF-8 line without its `\n` or `\r\n`; a line longer than `limit` bytes (16 MiB by default) is an error, and reading goes on from the middle of it. `writeChunk(data)` and `writeLine(line)` go to the system at once, without a buffer. `seek(position)`, `position()` and `size()` count bytes. `openUpdate` reads and writes; `openAppend` always writes at the end. Errors are `files.Error`.

Only files and character devices open: not directories, named pipes or sockets. `close` closes at once, and otherwise the last holder does; using a closed file fails.

Opening needs `files`, checked as for `files.read`, including a limit such as `files("data")`. An open `File` needs no permission, as an open `network.Connection`: whoever is handed one can use it, and only as it was opened.

## Live processes

`process.run` waits for the program to end. `process.start` gives a `process.Child` to talk to while it runs, without a shell, with pipes as its standard input, output and errors.

```ray
child = try process.start("sort")
try child.writeLine("pear")
try child.writeLine("apple")
child.closeInput()
first = try child.readLine(timeout: 5000)   // `none` once the output ends
status = try child.wait()                   // 128 + the signal when a signal ended it
```

`writeChunk(data)` and `writeLine(line)` write its input, and `closeInput()` ends it. `readChunk` and `readLine` read its output, `readErrorChunk` and `readErrorLine` its errors, with `limit` as for files. Without `timeout` they wait; with it, in milliseconds up to 3600000, waiting longer is an error. `wait(timeout)` gives `none` if it is still running then, so `wait(timeout: 0)` asks without waiting. It does not end the input: call `closeInput` first when the program waits for it. `terminate()` sends SIGTERM and `kill()` SIGKILL. Errors are `process.Error`.

While one stream is read, written or waited for, the others are collected too, so neither side stops on a full pipe. At most 64 MiB of each unread stream is kept; beyond it the program waits, and waiting for something else is an error. Writing to a program that no longer reads is an error, not the end of this one.

`close` kills it if it still runs, waits for it and closes its pipes, and so does dropping the last reference. When this program ends, by returning, `process.exit`, a panic or a signal, its children are killed. Only the program started is killed, not the ones it started in turn.

Starting needs `process`, and `process("git")` limits it as for `process.run`. A `Child` needs no permission.

## Raw terminal

```ray
raw = try terminal.raw()                    // uses console
size = try terminal.size()                  // `columns` and `rows`
match try raw.readKey(timeout: 100) {
  key: terminal.Key => console.write(key)
  none => {}                                // nothing in 100 ms
}
```

In raw mode `readKey` gives each key as it is pressed, without showing it. A `terminal.Key` is `Character(text)`, `Enter`, `Escape`, `Backspace`, `Tab`, `Up`, `Down`, `Left`, `Right`, `Home`, `End`, `PageUp`, `PageDown`, `Delete`, `Control(letter)` or `Unknown(sequence)`. Ctrl-C, Ctrl-Z and Ctrl-\ keep their usual effect. Output is written as always.

The terminal is restored by `close`, when the last reference goes, and when the program ends: returning, `process.exit`, a panic, or a signal that ends it. Suspending it restores the terminal and resuming it in the foreground sets raw mode again. Nothing can restore it after SIGKILL. `raw` fails when standard input is not a terminal or is already raw, and `size` when there is no terminal or it does not say its size. Errors are `terminal.Error`.

Do not mix `readKey` with `console.readLine`, which reads ahead.

## Compression

```ray
small = try compression.compress(data)                          // gzip; `level` 0 to 9, 6 by default
back = try compression.decompress(small, limit: 1048576)
```

`decompress` fails when the result would have more than `limit` bytes (16 MiB by default, at most 1 GiB), so a small input cannot fill the memory. Members one after another are read as one. Errors are `compression.Error { message }`.

## Bounded generics

`<T: Number>` can be added and subtracted; `<T: Ordered>` (numbers and texts) can be compared with `<`.

```ray
function largest<T: Ordered>(values: List<T>): T? { ... }
```


## Not in this version

Reconnecting server-sent events, HTTP trailers, client certificates or certificate authorities of your own for HTTP.

## Known limits

- `Decimal` keeps 18 decimal places and reaches about ±1.7 × 10²⁰. A value with up to 6 places within about ±4.6 × 10¹² costs no allocation; any other one is a counted object.
- `parallel` cancels cooperatively: network, files, processes and `clock.sleep` are interrupted, and a computing task stops at its next loop iteration or call of a function to itself. A `transaction` is left by its own `commit` or `rollback`, so a loop inside one is not stopped, and neither is recursion through another function.
- Recursion that is too deep ends the program with a message.
- Source nested more than 500 levels is rejected.
- Limited `files` reuses the descriptor opened by the permission check for existing paths. Creating a new path still validates its existing parent just before the call, so another process could swap that parent in between.
