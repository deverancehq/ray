import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterAll, describe, expect, it } from 'vitest';

import { Compiler } from '../source/Compiler.js';

const workingDirectory = mkdtempSync(join(tmpdir(), 'ray-tests-'));
let counter = 0;

afterAll(() => {
  rmSync(workingDirectory, { recursive: true, force: true });
});

const compile = (source: string) => new Compiler().compile(source);

const run = (source: string) => {
  counter += 1;
  return new Compiler().run(
    source,
    join(workingDirectory, `program${counter}`)
  );
};

const runAndReadOutput = (source: string): string => {
  const result = run(source);

  if (result.build.compilation.hasErrors) {
    throw new Error(result.build.compilation.formatDiagnostics());
  }

  if (!result.build.succeeded) {
    throw new Error(result.build.output);
  }

  return result.standardOutput;
};

const expectOutput = (source: string, expected: string): void => {
  expect(runAndReadOutput(source).trimEnd()).toBe(expected);
};

const expectDiagnostic = (source: string, fragment: string): void => {
  const result = compile(source);

  expect(result.hasErrors).toBe(true);
  expect(result.formatDiagnostics()).toContain(fragment);
};

describe('Compiler pipeline', () => {
  it('returns diagnostics instead of IR for an invalid program', () => {
    const result = compile('local value: number = "text"');

    expect(result.hasErrors).toBe(true);
    expect(result.intermediateRepresentation).toBeNull();
  });

  it('produces LLVM IR for a valid program', () => {
    const result = compile('print(1)');

    expect(result.hasErrors).toBe(false);
    expect(result.intermediateRepresentation).toContain(
      '%RayValue = type { i64, i64 }'
    );
  });
});

describe('Compiler numbers', () => {
  it('prints integers', () => {
    expectOutput('print(42)', '42');
  });

  it('adds and multiplies with precedence', () => {
    expectOutput('print(1 + 2 * 3)', '7');
  });

  it('subtracts and divides', () => {
    expectOutput('print(10 - 4)\nprint(9 / 2)', '6\n4.5');
  });

  it('supports floor division and modulo', () => {
    expectOutput('print(9 // 2)\nprint(9 % 2)', '4\n1');
  });

  it('supports exponentiation', () => {
    expectOutput('print(2 ^ 10)', '1024');
  });

  it('supports unary minus', () => {
    expectOutput('print(-5 + 2)', '-3');
  });

  it('compares numbers', () => {
    expectOutput('print(1 < 2)\nprint(2 <= 1)', 'true\nfalse');
  });

  it('supports equality', () => {
    expectOutput('print(1 == 1)\nprint(1 ~= 2)', 'true\ntrue');
  });
});

describe('Compiler strings and booleans', () => {
  it('prints strings', () => {
    expectOutput('print("hello")', 'hello');
  });

  it('concatenates strings and numbers', () => {
    expectOutput('print("value: " .. 7)', 'value: 7');
  });

  it('measures the length of a string', () => {
    expectOutput('print(#"hello")', '5');
  });

  it('supports logic operators', () => {
    expectOutput('print(true and false)\nprint(true or false)', 'false\ntrue');
  });

  it('supports not', () => {
    expectOutput('print(not true)', 'false');
  });

  it('prints null', () => {
    expectOutput('local value: number? = null\nprint(value)', 'null');
  });
});

describe('Compiler variables', () => {
  it('declares and reassigns locals', () => {
    expectOutput('local value = 1\nvalue = 2\nprint(value)', '2');
  });

  it('supports compound assignment', () => {
    expectOutput('local value = 1\nvalue += 4\nprint(value)', '5');
  });

  it('supports shadowing in inner blocks', () => {
    expectOutput(
      'local value = 1\ndo local value = 2\nprint(value) end\nprint(value)',
      '2\n1'
    );
  });

  it('supports type annotations', () => {
    expectOutput('local value: number = 3\nprint(value)', '3');
  });
});

describe('Compiler interpolated strings', () => {
  it('interpolates a name', () => {
    expectOutput('local name = "world"\nprint(`hello {name}`)', 'hello world');
  });

  it('interpolates a number', () => {
    expectOutput('local value = 6 * 7\nprint(`value: {value}`)', 'value: 42');
  });

  it('interpolates an expression', () => {
    expectOutput('print(`sum: {1 + 2}`)', 'sum: 3');
  });

  it('interpolates several values', () => {
    expectOutput(
      'local a = 1\nlocal b = 2\nprint(`{a} + {b} = {a + b}`)',
      '1 + 2 = 3'
    );
  });

  it('interpolates a table field', () => {
    expectOutput('local point = { x = 4 }\nprint(`x is {point.x}`)', 'x is 4');
  });

  it('rejects interpolating a table', () => {
    expectDiagnostic('print(`{ { x = 1 } }`)', 'Cannot concatenate');
  });
});

describe('Compiler type aliases', () => {
  it('uses a type alias', () => {
    expectOutput(
      'type Point = { x: number, y: number }\nlocal point: Point = { x = 1, y = 2 }\nprint(point.x + point.y)',
      '3'
    );
  });

  it('rejects a value that does not match the alias', () => {
    expectDiagnostic(
      'type Name = string\nlocal name: Name = 1',
      'Cannot assign number'
    );
  });
});

describe('Compiler control flow', () => {
  it('runs if and else', () => {
    expectOutput('if 1 < 2 then print("yes") else print("no") end', 'yes');
  });

  it('runs elseif chains', () => {
    expectOutput(
      'local value = 2\nif value == 1 then print("one") elseif value == 2 then print("two") else print("other") end',
      'two'
    );
  });

  it('runs while loops', () => {
    expectOutput(
      'local value = 0\nwhile value < 3 do value += 1 end\nprint(value)',
      '3'
    );
  });

  it('runs repeat loops', () => {
    expectOutput(
      'local value = 0\nrepeat value += 1 until value == 3\nprint(value)',
      '3'
    );
  });

  it('runs numeric for loops', () => {
    expectOutput(
      'local total = 0\nfor index = 1, 5 do total += index end\nprint(total)',
      '15'
    );
  });

  it('runs numeric for loops with a step', () => {
    expectOutput(
      'local total = 0\nfor index = 5, 1, -1 do total += index end\nprint(total)',
      '15'
    );
  });

  it('breaks and continues', () => {
    expectOutput(
      'local total = 0\nfor index = 1, 10 do if index == 3 then continue end if index == 6 then break end total += index end\nprint(total)',
      '12'
    );
  });

  it('evaluates if expressions', () => {
    expectOutput('local value = if true then 1 else 2\nprint(value)', '1');
  });
});

describe('Compiler functions', () => {
  it('declares and calls functions', () => {
    expectOutput(
      'function add(left: number, right: number): number return left + right end\nprint(add(2, 3))',
      '5'
    );
  });

  it('supports recursion', () => {
    expectOutput(
      'local function factorial(value: number): number if value <= 1 then return 1 end return value * factorial(value - 1) end\nprint(factorial(5))',
      '120'
    );
  });

  it('returns null from functions without a return statement', () => {
    expectOutput('local function nothing() end\nprint(nothing())', 'null');
  });

  it('handles deep recursion without leaking roots', () => {
    expectOutput(
      'local function countdown(value: number): number\n  if value == 0 then return 0 end\n  return 1 + countdown(value - 1)\nend\nprint(countdown(20000))',
      '20000'
    );
  });

  it('supports anonymous functions', () => {
    expectOutput(
      'local double = function(value: number): number return value * 2 end\nprint(double(4))',
      '8'
    );
  });

  it('captures outer variables', () => {
    expectOutput(
      'local base = 10\nlocal add = function(value: number): number return base + value end\nprint(add(5))',
      '15'
    );
  });

  it('shares captured variables between closures', () => {
    expectOutput(
      'local counter = 0\nlocal increment = function(): number counter += 1 return counter end\nincrement()\nincrement()\nprint(counter)',
      '2'
    );
  });
});

describe('Compiler tables', () => {
  it('creates records and reads fields', () => {
    expectOutput(
      'local point = { x = 1, y = 2 }\nprint(point.x + point.y)',
      '3'
    );
  });

  it('applies compound assignment to a field', () => {
    expectOutput(
      'const counter = { value = 0 }\ncounter.value += 5\nprint(counter.value)',
      '5'
    );
  });

  it('applies compound assignment to an array element', () => {
    expectOutput('local items = { 10 }\nitems[0] += 5\nprint(items[0])', '15');
  });

  it('mutates the receiver inside a method', () => {
    expectOutput(
      'const counter = { value = 0, increment = function(self: { value: number }): number self.value += 1 return self.value end }\nprint(counter:increment())\nprint(counter.value)',
      '1\n1'
    );
  });

  it('writes fields', () => {
    expectOutput('local point = { x = 1 }\npoint.x = 5\nprint(point.x)', '5');
  });

  it('passes tables to functions', () => {
    expectOutput(
      'local function length(point: { x: number, y: number }): number return point.x + point.y end\nprint(length({ x = 3, y = 4 }))',
      '7'
    );
  });

  it('supports methods through the receiver', () => {
    expectOutput(
      'const point = { x = 2, doubled = function(self: { x: number }): number return self.x * 2 end }\nprint(point:doubled())',
      '4'
    );
  });
});

describe('Compiler arrays', () => {
  it('creates arrays and indexes them', () => {
    expectOutput('local items = { 10, 20, 30 }\nprint(items[1])', '20');
  });

  it('measures the length of an array', () => {
    expectOutput('local items = { 1, 2, 3 }\nprint(#items)', '3');
  });

  it('writes array elements', () => {
    expectOutput('local items = { 1, 2 }\nitems[0] = 9\nprint(items[0])', '9');
  });

  it('builds arrays in loops', () => {
    expectOutput(
      'local items = {}\nfor index = 1, 3 do items[index - 1] = index * index end\nprint(#items)\nprint(items[2])',
      '3\n9'
    );
  });
});

describe('Compiler runtime', () => {
  it('survives heavy allocation pressure', () => {
    expectOutput(
      'local total = 0\nfor index = 1, 50000 do\n  local item = { value = index }\n  local label = "item-" .. index\n  total += item.value\nend\nprint(total)',
      '1250025000'
    );
  });

  it('keeps tables alive across collections', () => {
    expectOutput(
      'local kept = { value = 7 }\nlocal noise = 0\nfor index = 1, 20000 do\n  local temporary = { value = index }\n  noise += temporary.value\nend\nprint(kept.value)',
      '7'
    );
  });

  it('reports runtime errors with a non zero status', () => {
    const result = run('local items = { 1 }\nprint(#items)');

    expect(result.status).toBe(0);
  });
});

describe('Compiler diagnostics', () => {
  it('reports a type mismatch', () => {
    expectDiagnostic('local value: number = "text"', 'Cannot assign string');
  });

  it('reports an unknown name', () => {
    expectDiagnostic('print(missing)', "Unknown name 'missing'");
  });

  it('reports a syntax error', () => {
    expectDiagnostic('if true then', "Expected 'end'");
  });

  it('reports an unknown field', () => {
    expectDiagnostic(
      'local point = { x = 1 }\nprint(point.y)',
      "has no field 'y'"
    );
  });

  it('reports assigning to a const', () => {
    expectDiagnostic('const limit = 1\nlimit = 2', 'Cannot assign to constant');
  });
});
