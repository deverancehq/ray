---
name: syntax
description: Use before writing or editing any .ray file. How Ray differs from Rust and TypeScript (declarations, unions, match, modules, numbers) and the errors those habits produce.
---

# Ray syntax

Ray looks like Rust and TypeScript and is neither. Look things up instead of guessing:
`rayline guide basics|types|numbers`, `rayline doc files` (library signatures, run inside a project), `rayline explain <code>` (the code is the word in `error[...]`). Run `rayline check` after each change.

```ray
import console

type User { name: Text, age: Integer = 0 }
type Shape = Circle(radius: Integer) | Square(side: Integer)
type Month = Integer where self >= 1 and self <= 12

function area(shape: Shape): Integer {
  return match shape {
    Circle(radius) => 3 * radius * radius
    Square(side) => side * side
  }
}

function find(): Integer? {
  return none
}

function main() uses console {
  mutable users = [User(name: "Ann", age: 31)]
  users.push(User(name: "Eva").with(age: 20))
  for user in users.filter(u => u.age > 18) {
    console.write("{user.name} {area(Square(side: 2))}")
  }
  port = find() or 8080
  june: Month = 6
  next = Month(june + 1) or return
  console.write("{port} {next} {users.length}")
}
```

## What differs

- No `;`, `let`, `const`, classes, `null`, exceptions, `async`, globals or shadowing. `x = 1` is fixed, `mutable x = 1` changes.
- Unused variables, imports and results are errors. `_ = f()` discards, `_name` is kept unused.
- `function name(a: T, mutable b: U = d): R fails E uses perms`. `return` is written.
- `and`, `or`, `not`. Double quotes only, `{value}` interpolates.
- `type U { a: Text }` record, `type S = A | B(n: Integer)` union, `type Id = Text` nominal (`Id("x")` wraps, `Text(id)` unwraps). One fieldless variant is `type E = | Only`.
- Missing values are `T?` with `none`; `value or fallback` replaces them.
- Arguments must be named when two parameters share a type: `move(from: a, to: b)`.
- `if` and `match` are values. `match` is exhaustive, one case per line, no commas. A `Boolean` match needs `_`.
- Methods are `public` functions whose first parameter is a type of their module. Interfaces: `type Square {..} is Shape`.
- `length` and `empty` are properties. `list[i]` and `map[key]` panic when absent, `map.get(key)` gives `V?`. `Text` has no `[...]`.
- Anonymous functions copy what they capture and cannot change it.
- `Integer`, `Decimal` and `Float` never convert by themselves: `Decimal(x)`. `19.99` is a `Decimal`.
- Modules: `import files` (then `files.read`), `import source.users { User }`. No aliases, `*` or relative paths. `console` must be imported too.

## Mistakes and real errors

| Written | Error |
|---|---|
| `x = 1;` | `Ray does not use `;`` |
| `let x = 1` | `Ray has no `let`` |
| `fn`, `struct`, `enum`, `class`, `const X` | `invalid declaration` (the help says what to write) |
| `loop {}` | `Ray has no `loop`` (write `while true`) |
| `a ? b : c` | `Ray has no `condition ? a : b`` |
| `a && b` | `Ray writes `and`, not `&&`` |
| `elif` | `each statement goes on its own line` (write `else if`) |
| `'a'` | `texts use double quotes` |
| `"${x}"` | `interpolation is `{value}`, without `$`` |
| `null` | ``null` does not exist` |
| `x = 2` on a fixed name | ``x` is not mutable` |
| `list.length()` | ``List<Integer>` has no method `length`` |
| `"abc"[0]` | `only `List` and `Map` support `[...]`` |
| `["a": 1]` | `a map is written with braces` |
| `Decimal` times `Integer` variables | `expected `Decimal`, found `Integer`` |
| `f(1, 2)` on same-typed parameters | `name the argument `a`` |

See `ray:effects` for `fails` and `uses`, `ray:testing` for tests.
