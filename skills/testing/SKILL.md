---
name: testing
description: Use when writing, running or fixing Ray tests, deciding which file a test goes in, faking time, network, files or environment, or measuring coverage and benchmarks.
---

# Testing

`rayline guide testing`, `rayline explain test`, `rayline explain layout`, `rayline explain substitute`.

## Where tests go

`tests/` mirrors `source/`. There is no other place and no setting.

```text
source/cart.ray            tests/cart.test.ray
source/shop/price.ray      tests/shop/price.test.ray
```

A test file is part of the module it mirrors: it sees everything that module declares and imports, private or not. Do not import the module under test, and do not make names `public` for tests. Add only other imports and helpers.

`rayline test` runs the affected tests (pure unchanged ones come from cache). `rayline test source/shop` or `source/shop/price.ray` runs the mirroring tests, as do the `tests/` paths. Also `--only name`, `--all`, `--no-cache`, `--seed n`, `--timeout s`, `--coverage`.

A single file outside a project holds its own tests.

## Writing them

`test "name" with substitutes uses perms { }`. `expect condition` is the only assertion; on failure it shows the values of the parts. `expect call() fails Variant` checks an error. A test with parameters runs 100 times with generated values.

```ray
import http
import time

type Lookup = | NotFound

function load(id: Text): Text fails Lookup uses network {
  reply = http.get("https://example.com/{id}") or _ => fail NotFound
  if reply.status == 404 {
    fail NotFound
  }
  return reply.body
}

test "an unknown user" with http.fake([http.fakeReply(url: "*", status: 404)]) {
  expect load("0") fails NotFound
}

test "time stands still" with time.fixed(time.Instant(0)) {
  expect Integer(time.now()) == 0
}

suite "lists" {
  test "reversing twice changes nothing" (values: List<Integer>) {
    expect values.reverse().reverse() == values
  }
}
```

Substitutes: `http.fake`, `time.fixed`, `random.seeded`, `environment.fake`, `files.temporary` (relative paths only). Each grants its permission to the whole test. Real effects need `uses` on the test or on its `suite`.

`benchmark "name" { }` blocks go in any `.ray` file, by habit `source/cart.bench.ray`, and run only with `rayline bench`.

## Mistakes and real errors

| Done | Error |
|---|---|
| `test` block in `source/` | `tests do not go in `source/`: move this one to `tests/shop/cart.test.ray`` |
| `source/x.test.ray` | `tests do not go in `source/`: move this file to `tests/x.test.ray`` |
| `tests/helper.ray` | `every file of `tests/` is `<path>.test.ray`: rename this one to `tests/helper.test.ray`` |
| test file with no module | `this file tests `source/gone.ray`, which does not exist` |
| importing the module under test | `the import `cart` is never used` |
| `assert a == b` | `each statement goes on its own line` (write `expect`) |
| `expect` outside a test | ``expect` only goes inside a `test`` |
| substitute outside `with` | `a substitute is only used in the `with` of a test` |
| touching the world without a substitute or `uses` | `missing permission `files`` |
