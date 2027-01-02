# Examples

Each file is a whole program. From the repository root:

```bash
rayline run examples/greet.ray -- Ann --loud
```

| File | Shows |
|---|---|
| [total.ray](total.ray) | records, loops and `mutable` |
| [greet.ray](greet.ray) | command line arguments |
| [users.ray](users.ray) | errors, permissions and an HTTP request |
| [server.ray](server.ray) | an HTTP server that shuts down cleanly |
| [streaming.ray](streaming.ray) | server-sent events, served and read in parts |
| [dynamic_json.ray](dynamic_json.ray) | JSON of unknown shape with `json.Value` |
| [concurrency.ray](concurrency.ray) | `parallel` and channels |
| [gradient.ray](gradient.ray) | writable `Bytes`, rows drawn in parallel |
| [shared_memory.ray](shared_memory.ray) | frames in shared memory, passed over a Unix socket (Linux) |
| [window.ray](window.ray) | a Wayland window in plain Ray, a square moved with W, A, S and D (Linux) |
| [vulkan.ray](vulkan.ray) | the GPU through Vulkan: an image painted and read back (Linux) |
| [system.ray](system.ray) | files by parts, a live process and raw keys (Linux) |
| [testing.ray](testing.ray) | `rayline test`, substitutes and generated values |
| [agent](agent) | a project with its `rayline.toml` |
