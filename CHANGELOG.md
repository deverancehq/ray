# Changelog
## 0.7.0 - 2027-01-01

### Features

- bytes: change chunks in place in parallelChunks

## 0.6.1 - 2027-01-01

### Fixes

- websockets: carry the handler of an accepted socket inside the reply
- process: show what was written before waiting for a child

### Documentation

- say that Ray is in development instead of naming a version

## 0.6.0 - 2027-01-01

### Features

- ship clang and lld with releases

## 0.5.0 - 2027-01-01

### Features

- toolchain: add benchmarks, line coverage and profiling
- postgres: add a connection pool and custom TLS certificates
- http: send and receive bodies in parts, with server-sent events
- system: read files by parts, talk to processes and read keys

### Fixes

- http: send 100 Continue before the head of a streamed reply
- http: accept a chunk line end split between reads
- process: keep a newline found in a line longer than the limit
- process: do not offset the null buffer of a stream nothing was read from
- http: carry the writer of a streamed reply inside the reply

## 0.4.0 - 2027-01-01

### Features

- bytes: write buffers in place and change chunks in parallel
- channels: add an optional timeout to receive, and closed
- net: add Unix sockets, TCP listeners and UDP
- **Breaking:** websockets: send and receive binary messages (websockets.receive gives websockets.Message? instead of Text?,
either TextMessage(text) or BinaryMessage(data). A text message that is not
valid UTF-8 is now an error.)
- compression: add gzip with a limit on the decompressed size
- debug: show Ray values in gdb and lldb
- lsp: go to implementation and type hierarchy for interfaces
- runtime: cancel parallel tasks that only compute
- runtime: map the case of all of Unicode
- memory: share memory and pass descriptors over Unix sockets
- ffi: add C types, structs, pointers, callbacks and dlopen
- selfhost: parse foreign declarations

### Fixes

- audit: include the permissions of tasks
- debug: read inline decimals in the debugger
- runtime: skip memcpy of an empty slice in ray_buffer_add
- runtime: cancel the tasks of a buffer chunk without crashing
- ffi: refuse C types too large to lay out
- ffi: tell callback threads apart after one has finished

### Performance

- runtime: hold small Decimal values inline

### Documentation

- bytes: describe buffers and add a gradient example
- spec: describe sockets, binary messages, timed receive and compression
- spec: mark lldb value printing as experimental
- ffi: specify the C boundary and add an example

## 0.3.0 - 2027-01-01

### Features

- **Breaking:** json: write unions without fields as strings (a variant of a union without fields is now "Tool" instead of {"kind":"Tool"}; the old form is still read. Truncated input now says it ends too soon.)
- http: give request headers and timeout defaults
- handle errors with any expression after or, and add set literals

### Fixes

- toolchain: keep errors after a syntax error and reach every workspace member
- format: break long unions on the first run
- check: say how to handle a call that fails inside a chain
- syntax: say that only a function bounds its type parameters
- check: accept variants as the keys of a map literal
- check: report success in projects that have tasks

### Documentation

- examples: add depot, a workspace with a library and a server
- examples: add a bookkeeping ledger and a calculator
- examples: add a job scheduler that runs in waves
- move the contribution and release guide to CONTRIBUTING.md

## 0.2.0 - 2027-01-01

### Features

- check: widen refined values to the type under them, and suggest `or return`
- http: add a `ready` callback to `serve`, and allow lambdas as defaults
- sqlite: add `memory`, which needs no permission
- text: add removePrefix, removeSuffix and toBytes

### Fixes

- check: accept bare calls that return Never, and `return` of a call that gives nothing
- check: name every argument after the first named one
- check: say to list a library type in the import braces
- json: name the field that failed to decode
- http: answer 500 instead of dropping an invalid reply header

### Documentation

- describe the new text, sqlite, http and default behaviour
- examples: add a link shortener

## 0.1.0 - 2027-01-01

First release.
