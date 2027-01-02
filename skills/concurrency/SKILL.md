---
name: concurrency
description: Use when Ray code must do things at the same time or share changing values (parallel blocks, parallelMap, channels, state). Ray has no async, await, threads or mutexes.
---

# Concurrency

`rayline explain parallel`, `rayline doc channels`, `rayline doc state`.

- `parallel { a = f()  g() }` on separate lines: each line is a call or `name = call`. All finish at the closing brace, then the names are usable. Fallible lines are `x = try f()`; the first failure cancels the rest (cooperatively, at IO, sleep or a loop iteration).
- `items.parallelMap(f)` keeps order, 32 at a time (`RAY_PARALLEL_LIMIT`).
- `channel(capacity)`: `send`, `receive(timeout:)` gives `T?`, `close()`, `closed()`, `for x in c` runs until closed and empty.
- `state.of(value)` with `get`/`set` is shared mutation for anonymous functions within ONE task. The type is `state.State<T>`.
- Tasks share no memory. Use channels (or the `memory` library, `ray:native`).

```ray
import channels { Channel, channel }
import console
import state

function produce(jobs: Channel<Integer>) {
  for i in range(0, 3) {
    jobs.send(i)
  }
  jobs.close()
}

function consume(jobs: Channel<Integer>): Integer {
  mutable total = 0
  for j in jobs {
    total = total + j
  }
  return total
}

function double(n: Integer): Integer {
  return n * 2
}

function main() uses console {
  jobs: Channel<Integer> = channel(2)
  parallel {
    produce(jobs)
    total = consume(jobs)
  }
  doubled = [1, 2].parallelMap(double)
  sum = state.of(0)
  _ = [1, 2].map(x => {
    sum.set(sum.get() + x)
    return x
  })
  console.write("{total} {doubled} {sum.get()}")
}
```

## Rejected by `check`

| Written | Error |
|---|---|
| `x = 1` inside `parallel` | `each task is a call` |
| a line using another line's result | ``x` does not exist` |
| `parallel { add(mutable a) }` | `a task cannot change a variable of the block` |
| `spawn(f)` | ``spawn` does not exist` |
| `channel()` | ``channel` is missing: capacity` |
| `c.receive() + 1` | ``+` does not work on `Integer?`` |

## Passes `check`, panics when run (test these)

| Code | Panic |
|---|---|
| `channel(0)` (no rendezvous channels) | `a channel holds between 1 and 16777216 values` |
| `receive` with no sender, or `for x in c` with no `close()` | `the channel would wait forever: every task is waiting` |
| `send` after `close` | `sent on a closed channel` |
| a `State` used in a `parallel` task | `a State was used from a task other than the one that made it` |
