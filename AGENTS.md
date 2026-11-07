# Ray — Engineering Guidelines

## 1. Project Philosophy

Ray is a statically typed programming language designed around modern, concise, and expressive syntax, with native compilation through LLVM.

Luau serves as an inspiration for syntax and ergonomics, not as a specification that Ray must reproduce.

The goal is to build a coherent language through deliberate design decisions, clean implementation, and incremental development.

Priorities:

1. Clarity and consistency.
2. Simplicity and expressiveness.
3. Predictable language semantics.
4. Reliable static typing.
5. Useful diagnostics and developer experience.
6. Correct native compilation.
7. Performance when justified by measurable needs.

Do not maximize feature count, abstraction, or code volume for their own sake.

## 2. Ownership and Decision-Making

The project owner makes the final decisions about Ray's language design, architecture, conventions, and scope.

- Treat existing project decisions and explicit instructions as authoritative.
- Do not silently establish new language-design rules.
- Do not assume a proposed design is approved merely because it seems conventional or technically elegant.
- Explain meaningful trade-offs when multiple approaches are reasonable.
- Recommend a preferred approach, with a concise explanation of why it fits Ray.
- Ask before making consequential decisions that have not already been established.
- Do not repeatedly ask for approval for routine implementation details that follow existing conventions.
- Never override an explicit project preference in favor of a generic best practice without discussing the conflict.

These guidelines establish defaults, not an exhaustive language specification. The project owner may change any convention or decision.

## 3. Core Engineering Principles

- **Clean code:** write code that is easy to read, understand, maintain, and change.
- **Meaningful names:** names should communicate purpose rather than implementation trivia.
- **Simplicity:** prefer the simplest implementation that correctly solves the actual problem.
- **Consistency:** follow established project conventions unless there is a concrete reason to change them.
- **Cohesion:** keep related behavior and responsibilities together.
- **Explicit behavior:** make important assumptions, invariants, and error conditions clear.
- **Incremental progress:** implement small, complete, verifiable changes.
- **Minimal scope:** avoid unrelated refactors and speculative features.
- **Correctness:** do not sacrifice correctness for brevity or cleverness.
- **Pragmatism:** do not apply a design pattern, abstraction, or principle mechanically when it makes the code worse.

## 4. Naming Conventions

Names are part of the public design of the codebase.

- Use clear, descriptive names.
- Avoid abbreviations, shortened words, and cryptic identifiers.
- Prefer complete words when naming variables, functions, classes, types, properties, files, and modules.
- Use established technical acronyms only when they are genuinely conventional and improve clarity, such as `AST`, `LLVM`, and `EBNF`.
- Avoid redundant names that repeat information already obvious from the surrounding context.
- Choose names that describe intent and responsibility, not incidental implementation details.
- Maintain consistent terminology across packages and language concepts.

### Generic Type Parameters

Use descriptive generic parameter names instead of single-letter placeholders.

Prefer:

- `TValue`
- `TElement`
- `TResult`
- `TToken`
- `TExpression`

Avoid:

- `T`
- `K`
- `V`
- `R`

Choose names that describe the role of the type parameter. Do not make names excessively long when a precise, readable name is available.

## 5. TypeScript Standards

Use TypeScript's type system to express the actual structure and guarantees of the implementation.

- Preserve the repository's strict TypeScript configuration.
- Never use `any`.
- Prefer precise types, discriminated unions, and type narrowing.
- Use `unknown` at genuinely untrusted boundaries and narrow it before use.
- Avoid unnecessary type assertions and non-null assertions.
- Do not suppress type errors simply to make a check pass.
- Prefer exhaustive handling of finite variants, such as token kinds and syntax node types.
- Keep interfaces and types focused on meaningful domain concepts.
- Prefer immutable bindings and data when they improve clarity and correctness.
- Do not introduce complicated immutability mechanisms without a concrete benefit.
- Avoid unnecessary overloads, wrappers, generic helpers, and layers of indirection.
- Keep public APIs intentional and minimal.

Follow the existing naming and export conventions. Do not introduce a new convention across the repository without a reason.

## 6. Clean Code and Abstraction

### Functions and Modules

- Give each function a clear, cohesive responsibility.
- Keep control flow straightforward.
- Prefer early returns when they make conditions easier to understand.
- Avoid deeply nested conditionals and unnecessary branching.
- Extract helpers when they clarify intent or eliminate meaningful duplication.
- Do not extract trivial expressions into functions solely to make functions shorter.
- Keep related implementation details close together.
- Separate responsibilities when doing so reduces coupling or improves comprehension.

### Abstraction

- Do not create abstractions for hypothetical future requirements.
- Avoid unnecessary factories, registries, dependency injection, generic frameworks, and indirection.
- Prefer direct implementations until a real need for reuse or separation appears.
- Do not duplicate substantial logic when a small, cohesive abstraction would improve maintainability.
- Do not force every function or class into a pattern such as SOLID when doing so adds complexity without value.

### Comments

- Prefer self-explanatory code.
- Do not write comments that merely restate an expression or function name.
- Document non-obvious decisions, invariants, limitations, and reasoning.
- Update comments when behavior changes.
- Never leave comments that describe behavior the implementation no longer has.

## 7. Error Handling and Diagnostics

Compiler errors are part of the language's user experience.

- Distinguish invalid source programs from internal compiler failures.
- Represent expected diagnostic conditions explicitly.
- Include source locations when available and relevant.
- Avoid swallowing errors or silently substituting arbitrary values.
- Do not use broad exception handling to conceal implementation defects.
- Keep diagnostics understandable and consistent.
- Preserve enough context to help users identify and correct the underlying problem.

## 8. Ray Language Design

### Syntax Specification

The canonical written grammar is:

`docs/grammar.ebnf`

- Inspect the existing grammar before proposing or implementing syntax changes.
- Treat the grammar as the primary written specification of syntactic structure.
- Keep grammar rules readable and consistent.
- Avoid ambiguity where practical.
- Do not change intended language behavior merely to accommodate an implementation shortcut.
- Update the grammar and relevant tests together when syntax changes.
- Distinguish syntactic validity from semantic validity.

The grammar does not, by itself, define every semantic rule of the language. Keep semantic decisions explicit as their implementation becomes necessary.

### Relationship with Luau

- Treat Luau as a source of inspiration, not a compatibility requirement.
- Evaluate borrowed features against Ray's goals.
- Do not implement a feature solely because Luau supports it.
- Do not inherit behavior without understanding its implications.
- Prefer a coherent design over superficial similarity.

### Static Typing

Ray is intended to use static typing.

- Keep type rules explicit and predictable.
- Separate parsing from semantic analysis conceptually.
- Design inference, generics, nullability, and other type-system features deliberately.
- Do not introduce unsupported assumptions about type safety or soundness.
- Test accepted and rejected programs as the type system evolves.

### Language Evolution

Before implementing a significant language feature, consider:

1. The problem it solves.
2. Its syntax and semantics.
3. Its interactions with existing features.
4. Its implications for parsing and type checking.
5. Its testing and diagnostic requirements.
6. Whether it belongs in the current development stage.

Present meaningful alternatives when the decision affects the language's long-term design. The project owner makes the final choice.

## 9. Repository Architecture

Follow the actual repository structure and workspace configuration.

Current structure:

- `packages/syntax/` — primitives only: source positions, spans, diagnostics, tokens and token kinds.
- `packages/lexer/` — the lexer that turns source text into tokens.
- `docs/grammar.ebnf` — the canonical written grammar.
- `packages/parser/` — the abstract syntax tree and the parser.
- `packages/validator/` — the type system and static analysis.
- `packages/generator/` — LLVM IR generation.
- `packages/compiler/` — the pipeline entry point that compiles, builds and runs programs.
- `packages/runtime/` — the C runtime: values, strings, tables, arrays, closures and the garbage collector.
- `apps/repl/` — the interactive prompt.
- Each TypeScript package keeps its code in `source/` and its tests in `tests/`, mirroring the same directory structure.
- The root contains workspace configuration, `tsconfig.base.json`, ESLint configuration, Vitest configuration, and commitlint configuration.

Do not assume that a root-level `source/` directory exists.

### Architecture Guidelines

- Inspect the actual workspace before adding or moving files.
- Respect established package boundaries.
- Avoid circular dependencies.
- Keep modules cohesive and dependencies explicit.
- Do not create a package for every conceptual responsibility prematurely.
- Avoid generic `common`, `utils`, or `core` packages without a concrete need.
- Do not create directories merely because a conventional architecture diagram contains them.
- Introduce new packages when their responsibility and boundaries are justified.
- Preserve existing public APIs unless a change is intentional.

The intended long-term separation between syntax, parsing, semantic analysis, compilation, code generation, and the CLI does not require all those packages to exist today.

## 10. Testing and Correctness

Tests should verify intended behavior rather than incidental implementation details.

- Use the repository's existing Vitest configuration and conventions.
- Add tests for new behavior and meaningful bug fixes.
- Prefer focused tests with descriptive names.
- Test public behavior when practical.
- Avoid brittle tests coupled to private implementation details.

### Syntax

When implementing grammar or parser behavior, test:

- Valid syntax.
- Invalid syntax.
- Nested expressions where applicable.
- Operator precedence and associativity when implemented.
- Lexical boundaries and malformed input where applicable.
- Regression cases for discovered bugs.

### Semantics and Compilation

As these capabilities are implemented:

- Test both accepted and rejected programs.
- Test semantic analysis independently when practical.
- Verify diagnostic content and source locations when relevant.
- Test generated program behavior, not only whether code generation completes.
- Keep tests aligned with the intended language specification.

Do not claim that a feature is complete merely because the code compiles.

## 11. Tooling and Dependencies

- Use pnpm for package management and workspace operations.
- Respect the package manager version declared by the repository.
- Inspect existing scripts before introducing new ones.
- Reuse established tooling where appropriate.
- Keep dependency additions intentional.
- Avoid dependencies for functionality that can be implemented simply with existing tools.
- Follow the existing ESLint, TypeScript, Vitest, and commitlint configurations.

### Formatting

- `lint-staged` handles formatting during the commit workflow.
- Do not run formatting commands automatically after every change.
- Do not reformat unrelated files during focused tasks.
- Format explicitly when requested or when a specific formatting problem needs to be resolved.
- Run the relevant linting, type-checking, and tests as appropriate to the change.

## 12. Engineering Workflow

For each task:

1. Inspect the relevant files and existing behavior.
2. Identify the actual requirement and relevant constraints.
3. Choose the smallest correct implementation.
4. Follow existing conventions and naming.
5. Add or update relevant tests.
6. Run appropriate verification commands.
7. Review the diff for regressions, unnecessary complexity, and unrelated changes.
8. Summarize the implementation and report verification results accurately.

Do not claim that checks passed unless they were actually executed successfully.

If a command fails, distinguish between a code defect, a test failure, and an environment or configuration problem.

## 13. Scope and Communication

- Solve the requested problem without silently expanding its scope.
- Do not perform unrelated refactors.
- Do not optimize without a meaningful reason.
- Do not add speculative compatibility layers.
- Do not introduce new language features or architectural conventions without justification.
- Explain consequential trade-offs concisely.
- State assumptions when they materially affect the result.
- Ask questions when a missing decision would significantly change the design.
- Otherwise, make reasonable local decisions that preserve established conventions.

## 14. Definition of Done

A change is complete when:

- It addresses the requested problem.
- It follows established project conventions.
- The implementation is clear and maintainable.
- Relevant tests have been added or updated.
- Appropriate checks have been executed and their results reported.
- The grammar and documentation remain consistent with behavior when relevant.
- No unnecessary dependencies or unrelated changes were introduced.

The objective is to build Ray deliberately: clean code, meaningful names, coherent language design, and the simplest implementation that correctly serves the project's goals.
