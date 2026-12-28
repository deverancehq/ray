# Benchmarks

Pairs of equivalent programs in Rose and Rust. Both check integer overflow, take their inputs as arguments and must print the same result.

```bash
python3 benchmarks/run.py
```

## Results

Ryzen 5 5600X, Linux, `-O3` on both, best of five. The machine was not idle (load about 3), so read small differences as noise.

| Benchmark | What it does | Rose | Rust | Ratio |
|---|---|---|---|---|
| `sort` | sorting 3 million integers | 0.073 s | 0.098 s | 0.7x |
| `trees` | allocating and walking trees | 0.287 s | 0.389 s | 0.7x |
| `fib` | recursive calls | 0.032 s | 0.035 s | 0.9x |
| `arithmetic` | 200 million integer operations | 0.567 s | 0.570 s | 1.0x |
| `text` | appending to a text 40 000 times | 0.001 s | 0.001 s | 1.3x |
| `map` | 5 million counter updates | 0.091 s | 0.053 s | 1.7x |
| `closures` | `map`, `filter`, `reduce` | 0.137 s | 0.052 s | 2.6x |

A ratio below 1 means Rose was faster. `text` is too short for its ratio to mean much.

## What makes release builds fast

- The program and the runtime are optimised together (`-flto`).
- A text nobody else holds is appended to in place.
- Numbers are sorted with a radix sort.
- Reference counts are atomic only once a thread exists.
- Functions without captures are constants, not allocations.
- Freed memory is kept for reuse instead of going back to the system.

Part of `sort` and `trees` comes from the algorithm and the allocator settings rather than the compiler: Rust's `sort` is a comparison sort, and a Rust program tuned the same way would also speed up.

## Where Rose is still behind

From reading the code; not profiled.

- `closures`: a function with captures is an indirect call, and each step builds its own list.
- `map`: the Rose program looks the key up three times; there is no single "update this entry".
