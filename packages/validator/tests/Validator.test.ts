import { describe, expect, it } from 'vitest';
import { Parser } from '@ray/parser';
import { Lexer } from '@ray/syntax';

import { Validator, ValidatorResult } from '../source/Validator.js';

const validate = (source: string): ValidatorResult => {
  const lexerResult = new Lexer(source).tokenize();
  const parserResult = new Parser(lexerResult.tokens).parseProgram();
  return new Validator().validate(parserResult.program);
};

const messagesOf = (result: ValidatorResult): string[] =>
  result.diagnostics.map((diagnostic) => diagnostic.message);

const expectValid = (source: string): ValidatorResult => {
  const result = validate(source);

  expect(messagesOf(result)).toEqual([]);
  return result;
};

const expectError = (source: string, fragment: string): ValidatorResult => {
  const result = validate(source);
  const messages = messagesOf(result);

  expect(result.hasErrors).toBe(true);
  expect(messages.join('\n')).toContain(fragment);
  return result;
};

describe('Validator declarations', () => {
  it('accepts a typed local', () => {
    expectValid('local count: number = 1');
  });

  it('infers the type of a local', () => {
    expectValid('local count = 1\ncount = 2');
  });

  it('rejects a mismatched initializer', () => {
    expectError('local count: number = "one"', 'Cannot assign string');
  });

  it('rejects a local without type or initializer', () => {
    expectError('local count', 'Cannot infer the type');
  });

  it('rejects a redeclaration in the same scope', () => {
    expectError('local count = 1\nlocal count = 2', 'Duplicate declaration');
  });

  it('allows shadowing in an inner scope', () => {
    expectValid('local count = 1\ndo local count = 2 end');
  });

  it('rejects assigning to a const', () => {
    expectError('const limit = 10\nlimit = 11', 'Cannot assign to constant');
  });

  it('rejects assigning to a parameter', () => {
    expectError(
      'local function identity(value) value = 2 end',
      'Cannot assign to parameter'
    );
  });

  it('rejects an assignment of the wrong type', () => {
    expectError('local count = 1\ncount = "one"', 'Cannot assign string');
  });

  it('rejects an unknown name', () => {
    expectError('print(missing)', "Unknown name 'missing'");
  });

  it('rejects an unknown type', () => {
    expectError('local value: integer = 1', "Unknown type 'integer'");
  });
});

describe('Validator operators', () => {
  it('accepts numeric arithmetic', () => {
    expectValid('local total = 1 + 2 * 3');
  });

  it('rejects arithmetic on strings', () => {
    expectError('local total = 1 + "two"', 'Expected a number');
  });

  it('accepts string concatenation', () => {
    expectValid('local label = "total: " .. 10');
  });

  it('rejects concatenating a boolean', () => {
    expectError('local label = "total: " .. true', 'Cannot concatenate');
  });

  it('accepts comparisons', () => {
    expectValid('local ordered = 1 < 2 and "a" < "b"');
  });

  it('rejects mixed comparisons', () => {
    expectError('local ordered = 1 < "two"', 'Cannot compare');
  });

  it('rejects non boolean logic operands', () => {
    expectError('local flag = 1 and true', 'Expected a boolean');
  });

  it('accepts the length of a string and an array', () => {
    expectValid(
      'local size = #"hello"\nlocal items = { 1, 2 }\nlocal count = #items'
    );
  });

  it('rejects the length of a number', () => {
    expectError('local size = #1', 'Cannot take the length');
  });
});

describe('Validator functions', () => {
  it('accepts a typed function', () => {
    expectValid(
      'function add(left: number, right: number): number return left + right end'
    );
  });

  it('rejects a wrong argument type', () => {
    expectError(
      'local function double(value: number): number return value * 2 end\ndouble("a")',
      'Cannot assign string'
    );
  });

  it('rejects the wrong number of arguments', () => {
    expectError(
      'local function double(value: number): number return value * 2 end\ndouble()',
      'Expected 1 argument'
    );
  });

  it('rejects a wrong return type', () => {
    expectError(
      'local function name(): string return 1 end',
      'Cannot assign number'
    );
  });

  it('infers the return type', () => {
    expectValid(
      'local function answer() return 42 end\nlocal value: number = answer()'
    );
  });

  it('allows recursion', () => {
    expectValid(
      'local function factorial(value: number): number if value <= 1 then return 1 end return value * factorial(value - 1) end'
    );
  });

  it('rejects calling a non function', () => {
    expectError('local value = 1\nvalue()', 'Cannot call');
  });

  it('rejects returning outside a function', () => {
    expectError('return 1', "Cannot use 'return' outside a function");
  });

  it('accepts closures capturing outer locals', () => {
    expectValid(
      'local base = 10\nlocal add = function(value: number): number return base + value end'
    );
  });
});

describe('Validator tables', () => {
  it('accepts a record literal and field access', () => {
    expectValid('local point = { x = 1, y = 2 }\nlocal x: number = point.x');
  });

  it('rejects an unknown field', () => {
    expectError(
      'local point = { x = 1 }\nlocal z = point.z',
      "has no field 'z'"
    );
  });

  it('rejects an empty field access on a number', () => {
    expectError('local value = 1\nlocal field = value.name', 'has no field');
  });

  it('rejects a wrong field assignment', () => {
    expectError(
      'local point = { x = 1 }\npoint.x = "one"',
      'Cannot assign string'
    );
  });

  it('accepts arrays and indexing', () => {
    expectValid('local items = { 1, 2, 3 }\nlocal first: number = items[0]');
  });

  it('rejects a non numeric index', () => {
    expectError(
      'local items = { 1 }\nlocal first = items["a"]',
      'indices must be numbers'
    );
  });

  it('rejects heterogeneous array literals', () => {
    expectError('local items = { 1, "two" }', 'same type');
  });

  it('accepts a declared table type', () => {
    expectValid('local point: { x: number, y: number } = { x = 1, y = 2 }');
  });

  it('rejects a table type with a missing field', () => {
    expectError(
      'local point: { x: number, y: number } = { x = 1 }',
      'Cannot assign'
    );
  });

  it('allows extra fields when the shape matches', () => {
    expectValid('local point: { x: number } = { x = 1, y = 2 }');
  });

  it('accepts methods through the receiver', () => {
    expectValid(
      'const counter = { value = 0, increment = function(self: { value: number }): number return self.value + 1 end }\nlocal next = counter:increment()'
    );
  });
});

describe('Validator control flow', () => {
  it('accepts boolean conditions', () => {
    expectValid(
      'local flag = true\nif flag then print(1) elseif not flag then print(2) else print(3) end'
    );
  });

  it('rejects a non boolean condition', () => {
    expectError('if 1 then print(1) end', 'Expected a boolean condition');
  });

  it('accepts loops with break and continue', () => {
    expectValid('while true do break end\nrepeat continue until true');
  });

  it('rejects break outside a loop', () => {
    expectError('break', "Cannot use 'break' outside a loop");
  });

  it('rejects continue outside a loop', () => {
    expectError('continue', "Cannot use 'continue' outside a loop");
  });

  it('rejects a non numeric for loop bound', () => {
    expectError(
      'for index = 1, "ten" do print(index) end',
      'Expected a number'
    );
  });

  it('accepts a numeric for loop', () => {
    expectValid('for index: number = 1, 10 do print(index) end');
  });

  it('accepts if expressions', () => {
    expectValid('local value = if true then 1 else 2');
  });

  it('unions the branches of an if expression', () => {
    const result = expectValid('local value = if true then 1 else "one"');
    const statement = result.program.body.statements[0];

    expect(statement?.kind).toBe('LocalStatement');
  });
});

describe('Validator type aliases', () => {
  it('accepts a type alias', () => {
    expectValid(
      'type Point = { x: number, y: number }\nlocal point: Point = { x = 1, y = 2 }'
    );
  });

  it('accepts an alias of an alias', () => {
    expectValid(
      'type Identifier = number\ntype Key = Identifier\nlocal key: Key = 1'
    );
  });

  it('rejects a value that does not match the alias', () => {
    expectError(
      'type Name = string\nlocal name: Name = 1',
      'Cannot assign number'
    );
  });

  it('rejects a duplicate alias', () => {
    expectError(
      'type Name = string\ntype Name = number',
      'Duplicate declaration of type'
    );
  });

  it('rejects a recursive alias', () => {
    expectError('type Loop = Loop', 'refers to itself');
  });

  it('rejects an alias of a builtin type name', () => {
    expectError('type number = string', 'Cannot redefine the builtin type');
  });

  it('rejects an alias inside a block', () => {
    expectError(
      'do type Name = string end',
      'must be declared at the top level'
    );
  });

  it('rejects an unknown type through an alias', () => {
    expectError('type Missing = Nope', "Unknown type 'Nope'");
  });
});

describe('Validator types', () => {
  it('accepts an optional initialized with null', () => {
    expectValid('local value: number? = null');
  });

  it('rejects assigning a non optional type to an optional', () => {
    expectError('local value: number? = true', 'Cannot assign boolean');
  });

  it('accepts a union member', () => {
    expectValid('local value: number | string = "one"');
  });

  it('rejects a value outside the union', () => {
    expectError('local value: number | string = true', 'Cannot assign boolean');
  });

  it('accepts a function type annotation', () => {
    expectValid(
      'local callback: (number) -> number = function(value) return value end'
    );
  });
});
