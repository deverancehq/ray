# Changelog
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
