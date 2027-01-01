# Changelog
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
