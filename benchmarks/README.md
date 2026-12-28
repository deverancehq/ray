# Benchmarks

Pairs of equivalent programs in Rose and Rust. Both check integer overflow, take their inputs as arguments and must print the same result.

```bash
python3 benchmarks/run.py
```

## Results

Ryzen 5 5600X, Linux, `-O3` on both, best of five. The machine was not idle (load about 3), so read small differences as noise.

| Benchmark | What it does | Rose | Rust | Ratio |
|---|---|---|---|---|
| `sort` | sorting 3 million integers | 0.081 s | 0.097 s | 0.8x |
| `trees` | allocating and walking trees | 0.175 s | 0.380 s | 0.5x |
| `fib` | recursive calls | 0.032 s | 0.035 s | 0.9x |
| `arithmetic` | 200 million integer operations | 0.565 s | 0.564 s | 1.0x |
| `text` | appending to a text 40 000 times | 0.001 s | 0.001 s | 1.3x |
| `map` | 5 million counter updates | 0.073 s | 0.056 s | 1.3x |
| `closures` | `map`, `filter`, `reduce` | 0.082 s | 0.054 s | 1.5x |

A ratio below 1 means Rose was faster. `text` is too short for its ratio to mean much.

## What makes release builds fast

- The program and the runtime are optimised together (`-flto`).
- A text nobody else holds is appended to in place.
- A constant list, map or record is built once. One letter texts are never allocated.
- A text remembers its length and the last place read, so reading it in order is linear.
- Numbers are sorted with a radix sort.
- Reference counts are atomic only once a thread exists.
- Functions without captures are constants, not allocations.
- Freed memory is kept for reuse instead of going back to the system, and each thread holds on to its small objects.

Part of `sort` and `trees` comes from the algorithm and the allocator settings rather than the compiler: Rust's `sort` is a comparison sort, and a Rust program tuned the same way would also speed up.

## Where Rose is still behind

From reading the code; not profiled.

- `closures`: a function with captures is an indirect call, and each step builds its own list.
- `map`: the Rose program looks the key up three times; the last entry found is remembered for scalar keys only.
