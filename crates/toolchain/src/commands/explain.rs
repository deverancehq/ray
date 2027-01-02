//! The rule behind each kind of diagnostic.
use std::process::ExitCode;

const CODES: &[(&str, &str)] = &[
    (
        "error",
        "Errors are values and never pass silently.

A function that can fail says so with `fails Type`. Whoever calls it chooses:

    user = try load(id)                      // propagate to the caller
    user = try load(id) or fail Missing      // turn it into your own error
    match load(id) {                         // handle it here
      user: User => console.write(user.name)
      NotFound(id) => console.write(\"no {id}\")
    }",
    ),
    (
        "permission",
        "A function declares everything it can touch.

    function save(text: Text) fails FileError uses files {
      try files.write(path: \"notes.txt\", content: text)
    }

The permissions are console, files, network, listen, environment, process,
clock, random and ffi. A caller declares the permissions of what it calls, so
the signature of `main` shows all a program can do.",
    ),
    (
        "ffi",
        "Foreign functions name a C library and a C symbol.

    foreign function strlen(text: Text): Integer from \"c\"

    function length(text: Text): Integer uses ffi {
      return strlen(text)
    }

Only what C understands crosses: Integer, Float, Boolean, Text, the fixed sizes
Signed8 to Unsigned64 and Float32, a `foreign type` (a C struct, or an opaque
one), Pointer<T> and Address (`?` when they may be null), Bytes and List<T>
with their length (`count: Unsigned64 = data.length`), `mutable` parameters C
writes, and callbacks with `UserData`. A value that does not fit stops the
program. Every call needs the `ffi` permission, which bypasses Ray's memory
safety; accept it only for libraries you trust.",
    ),
    (
        "layout",
        "`tests/` mirrors `source/`, and there is one place for every test.

    source/cart.ray            tests/cart.test.ray
    source/shop/price.ray      tests/shop/price.test.ray

Tests are written in `tests/`, never in `source/`. Every `.ray` file there is
`<path>.test.ray` for a module `source/<path>.ray`, whose private declarations
it sees without importing it. A module need not have tests.",
    ),
    (
        "substitute",
        "A test puts a substitute in place of what it would touch.

    test \"an unknown user\" with http.fake([http.fakeReply(url: \"*\", status: 404)]) {
      expect load(\"0\") fails NotFound
    }

`with` takes `http.fake`, `time.fixed`, `random.seeded`, `environment.fake` and
`files.temporary`. Each one allows the whole test what it stands in for, so the
test needs no `uses` for it. Nothing else may call them.",
    ),
    (
        "mutability",
        "Names do not change unless they say so.

    total = 0             // never changes
    mutable count = 0     // changes
    count = count + 1

Parameters never change: work on `mutable copy = parameter`.",
    ),
    (
        "unused",
        "Everything written is used.

An unused variable, import or result is usually a mistake, such as a typo that
creates a new variable. A name that starts with `_` is kept on purpose. To run
something only for its effect:

    _ = save(user)",
    ),
    (
        "name",
        "A name means one thing.

It must be declared before it is used, and cannot be declared again in an inner
scope. Items of other modules are written with their prefix (`users.find`) and
must be `public`.",
    ),
    (
        "type",
        "Every value has one type, checked before the program runs.

Numbers do not mix by themselves (`Decimal(count)`), a `T?` is opened with
`match`, and nominal types such as `type UserId = Text` are not their base type:

    id = UserId(\"1\")
    text = Text(id)",
    ),
    (
        "match",
        "A `match` covers every case.

    match shape {
      Circle(radius) => console.write(radius)
      _ => console.write(\"other\")
    }

Adding a variant to a union then shows every place that must handle it.",
    ),
    (
        "syntax",
        "There is one way to write each thing.

No `;`, `let`, `class`, `+=`, `===` or `await`. Blocks always use `{}`.
Keywords can name functions and members after a dot (`console.error`), while
`fail Variant` keeps its meaning. The reference of the language is SPEC.md.",
    ),
    (
        "capture",
        "An anonymous function copies what it captures when it is created.

    mutable total = 0
    add = (n: Integer) => { return n + total }   // `total` is copied: 0
    total = 4
    add(1)                                       // error: it would give 1, not 5

Create the function after the last change, or pass the value as a parameter.
A function used up by a call, as in `items.map(x => x + total)`, is fine.",
    ),
    (
        "parallel",
        "The tasks of a `parallel` block are independent calls.

    parallel {
      user = try load(\"1\")
      orders = try orders(\"1\")
    }

None can use what another produces.",
    ),
    (
        "import",
        "Modules are imported whole and used through their last name.

    import files           // files.read(...)
    import source.users               // used as users.find
    import source.users { User, find } // used as User and find
    import stripe          // a dependency of rayline.toml",
    ),
    (
        "test",
        "`expect` belongs to `test` blocks.

    test \"adds\" {
      expect add(a: 1, b: 2) == 3
    }",
    ),
];

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let known: Vec<&str> = CODES.iter().map(|c| c.0).collect();
    let [code] = args else { return Err(format!("usage: rayline explain <code>; codes: {}", known.join(", "))) };
    let Some((_, text)) = CODES.iter().find(|c| c.0 == code) else {
        let hint = ray_source::closest(code, known.iter().copied());
        let hint = hint.map_or_else(|| format!("codes: {}", known.join(", ")), |c| format!("did you mean `{c}`?"));
        return Err(format!("there is no code `{code}`; {hint}"));
    };
    println!("{text}");
    Ok(ExitCode::SUCCESS)
}
