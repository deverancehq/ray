# Ray in one page each

`rayline guide <topic>` prints one section. SPEC.md is the full reference.

## basics

No `;`, `let`, classes or exceptions. Blocks use `{}`, `return` is written,
names do not change unless `mutable`. Words, not symbols: `and`, `or`, `not`.
Anonymous functions copy what they capture: create them after the last change.
`for c in text` walks the characters.

```ray
import console

type User { name: Text, age: Integer = 0 }
type Shape = Circle(radius: Integer) | Square(side: Integer)

function area(shape: Shape): Integer {
  return match shape {
    Circle(radius) => 3 * radius * radius
    Square(side) => side * side
  }
}

function main() uses console {
  mutable users = [User(name: "Ann", age: 31)]
  users.push(User(name: "Eva"))
  for user in users.filter(u => u.age > 18) {
    console.write("{user.name} {area(Square(side: 2))}")
  }
}
```

## errors

A function that can fail says `fails Type`. `try` propagates, `or` replaces,
`match` handles. A missing value is `T?` with `none`.

```ray
import console

type LoadError = NotFound(id: Text)

function load(id: Text): Text fails LoadError {
  if id == "1" {
    return "Ann"
  }
  fail NotFound(id: id)
}

function main() uses console {
  match load("2") {
    name: Text => console.write(name)
    NotFound(id) => console.write("no {id}")
  }
  port = [8080].get(1) or 80
  console.write(port)
}
```

## json

`text.json<T>()` reads a known shape and `json.encode(value)` writes. For an
unknown shape read `json.Value`: `Null`, `Flag`, `Numeric`, `String`, `Array`,
`Object`.

```ray
import console
import json

function main() fails json.Error uses console {
  value = try "[1, true]".json<json.Value>()
  match value {
    Array(items) => console.write(items.length)
    _ => console.write(json.encode(value))
  }
}
```

## permissions

What a function touches is in its signature, after `uses`: `console`, `files`,
`network`, `listen`, `environment`, `process`, `clock`, `random`, `ffi`. A
caller declares what it calls. Limit one with `files("data")`,
`network("api.example.com")` or `process("git")`.

```ray
import console
import files

function main() uses console, files("data") {
  match files.read("data/notes.txt") {
    text: Text => console.write(text)
    error: files.Error => console.write(error.message)
  }
}
```

## testing

`with` puts substitutes in place of the world: `http.fake`, `time.fixed`,
`random.seeded`, `environment.fake`, `files.temporary`. A test with parameters
runs 100 times with generated values; a failure prints them, and
`rayline test --seed 3` tries others.

```ray
import http
import time

test "a fixed world" with time.fixed(time.Instant(0)), http.fake([http.fakeReply(url: "*", body: "hi")]) {
  expect Integer(time.now()) == 0
  match http.get("https://example.com") {
    reply: http.Response => expect reply.body == "hi"
    error: http.Error => expect error.status == 0
  }
}

test "reversing twice changes nothing" (values: List<Integer>) {
  expect values.reverse().reverse() == values
}

suite "numbers" {
  test "adds" {
    expect 1 + 1 == 2
  }
}
```

In a project, tests go only in `tests/`, which mirrors `source/`:
`tests/shop/cart.test.ray` tests `source/shop/cart.ray` and sees all it declares
and imports, private or not, without importing it. `rayline test source/shop`
runs `tests/shop/`. A single file outside a project holds its own tests.

## types

Types are nominal. `where` adds a condition every value holds: a literal is
checked when compiling, `Month(x)` gives `Month?`, and JSON or database values
are checked when read. Arithmetic gives the plain number back. Compiling judges
a literal whose condition uses only `self`, literals, comparisons, `and`, `or`,
`not`, `.length` and integer `+`, `-`, `%`; a method call in it waits for run time.

```ray
import console

type Month = Integer where self >= 1 and self <= 12

function main() uses console {
  june: Month = 6
  next = Month(june + 1) or return
  console.write(next)
}
```

## numbers

`Integer` is 64 bits and stops on overflow. `Decimal` is exact, with 18 places:
a literal such as `19.99` is one. `Float` is for speed. They do not mix:
`Integer(x)`, `Decimal(x)`, `Float(x)`.

## tools

- `rayline check --json` errors with their fixes; `--fix` applies the safe ones.
- `rayline show name --callers` one declaration and who uses it.
- `rayline doc name` public signatures.
- `rayline audit` what the program can touch.
- `rayline explain <code>` the rule behind an error.
- `rayline test`, `rayline run`, `rayline build`, `rayline format`.
- `rayline test --coverage` lines no test runs.
- `rayline bench` times `benchmark "name" { ... }` blocks (in `cart.bench.ray`).
- `rayline profile` CPU time by function and line, through Linux `perf`.
