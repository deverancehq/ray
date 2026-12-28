# Benchmarks

Pairs of equivalent programs in Rose and Rust. Both check integer overflow, hide their inputs from the optimiser and must print the same result.

```bash
python3 benchmarks/run.py
```

## Results

Ryzen 5 5600X, Linux, `-O3` on both, best of five. The machine was not idle (load about 3), so read small differences as noise.

| Benchmark | What it does | Rose | Rust | Ratio |
|---|---|---|---|---|
| `fib` | recursive calls | 0.032 s | 0.032 s | 1.0x |
| `arithmetic` | 200 million integer operations | 0.594 s | 0.572 s | 1.0x |
| `trees` | allocating and walking trees | 0.367 s | 0.386 s | 1.0x |
| `map` | 5 million counter updates | 0.110 s | 0.057 s | 1.9x |
| `closures` | `map`, `filter`, `reduce` | 0.269 s | 0.068 s | 4x |
| `sort` | sorting 3 million integers | 0.782 s | 0.106 s | 7x |
| `text` | appending to a text 40 000 times | 0.020 s | 0.001 s | 15x or more |

## Why the slow ones are slow

From reading the code; not profiled.

- `sort`: a merge sort of positions that asks for the kind of key on every comparison, instead of sorting the values.
- `closures`: every anonymous function is an indirect call that LLVM cannot inline, and each step builds its list.
- `map`: the Rose program looks the key up three times; there is no single "update this entry".
- `text`: every append copies the whole text, so the time grows with the square of the length.
