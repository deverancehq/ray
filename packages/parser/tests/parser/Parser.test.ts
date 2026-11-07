import { describe, expect, it } from 'vitest';
import { Token } from '@ray/syntax';
import { Lexer } from '@ray/lexer';

import {
  ArrayExpression,
  BinaryExpression,
  CallExpression,
  Expression,
  IdentifierExpression,
  IfExpression,
  IndexExpression,
  MemberExpression,
  NumberLiteral,
  ParenthesizedExpression,
  StringLiteral,
  TableExpression,
  UnaryExpression,
} from '../../source/abstract-syntax-tree/Expression.js';
import {
  AssignmentStatement,
  ConstStatement,
  ExpressionStatement,
  FunctionDeclaration,
  IfStatement,
  LocalStatement,
  NumericForStatement,
  RepeatStatement,
  ReturnStatement,
  Statement,
  WhileStatement,
} from '../../source/abstract-syntax-tree/Statement.js';
import {
  NamedType,
  OptionalType,
  UnionType,
} from '../../source/abstract-syntax-tree/TypeNode.js';
import { Parser, ParserResult } from '../../source/parser/Parser.js';

const tokensOf = (source: string): readonly Token[] =>
  new Lexer(source).tokenize().tokens;

const parse = (source: string): ParserResult =>
  new Parser(tokensOf(source)).parseProgram();

const firstStatement = (source: string): Statement => {
  const statement = parse(source).program.body.statements[0];

  if (statement === undefined) {
    throw new Error(`No statement parsed from: ${source}`);
  }

  return statement;
};

const statementSource = (statement: Statement): string => {
  const expression = (statement as { initializer?: Expression }).initializer;
  return expression === undefined ? '' : sourceOf(expression);
};

const sourceOf = (expression: Expression): string => {
  switch (expression.kind) {
    case 'NumberLiteral':
      return String(expression.value);
    case 'StringLiteral':
      return JSON.stringify(expression.value);
    case 'IdentifierExpression':
      return expression.name;
    case 'BooleanLiteral':
      return String(expression.value);
    case 'NullLiteral':
      return 'null';
    case 'BinaryExpression':
      return `${sourceOf(expression.left)} ${expression.operator} ${sourceOf(expression.right)}`;
    case 'UnaryExpression':
      return `${expression.operator} ${sourceOf(expression.operand)}`;
    case 'ParenthesizedExpression':
      return `(${sourceOf(expression.inner)})`;
    case 'CallExpression':
      return `${sourceOf(expression.callee)}(...)`;
    case 'MemberExpression':
      return `${sourceOf(expression.target)}.${expression.name}`;
    case 'IndexExpression':
      return `${sourceOf(expression.target)}[${sourceOf(expression.index)}]`;
    case 'InterpolatedStringExpression':
      return expression.parts
        .map((part) => (typeof part === 'string' ? part : sourceOf(part)))
        .join('');
    case 'TableExpression':
      return expression.fields
        .map((field) => `${field.name} = ${sourceOf(field.value)}`)
        .join(', ');
    case 'ArrayExpression':
      return expression.elements.map((element) => sourceOf(element)).join(', ');
    case 'IfExpression':
      return `if ${sourceOf(expression.condition)} then ${sourceOf(expression.thenExpression)} else ${sourceOf(expression.elseExpression)}`;
    case 'FunctionExpression':
      return 'function';
  }
};

const expressionOf = (source: string): Expression => {
  const statement = firstStatement(`local value = ${source}`);

  if (statement.kind !== 'LocalStatement' || statement.initializer === null) {
    throw new Error(`No initializer parsed from: ${source}`);
  }

  return statement.initializer;
};

describe('Parser expressions', () => {
  it('parses a number literal', () => {
    const expression = expressionOf('42');

    expect(expression).toBeInstanceOf(NumberLiteral);
    expect((expression as NumberLiteral).value).toBe(42);
  });

  it('parses hexadecimal and binary literals', () => {
    expect((expressionOf('0xFF') as NumberLiteral).value).toBe(255);
    expect((expressionOf('0b1010') as NumberLiteral).value).toBe(10);
  });

  it('parses strings with escapes', () => {
    expect((expressionOf('"a\\nb"') as StringLiteral).value).toBe('a\nb');
  });

  it('parses long strings', () => {
    expect((expressionOf('[[hello]]') as StringLiteral).value).toBe('hello');
  });

  it('parses identifiers', () => {
    expect((expressionOf('value') as IdentifierExpression).name).toBe('value');
  });

  it('applies multiplication before addition', () => {
    expect(sourceOf(expressionOf('1 + 2 * 3'))).toBe('1 Add 2 Multiply 3');
  });

  it('applies comparison below arithmetic', () => {
    expect(sourceOf(expressionOf('1 + 2 < 3'))).toBe('1 Add 2 LessThan 3');
  });

  it('applies and below comparison', () => {
    expect(sourceOf(expressionOf('a < b and c'))).toBe('a LessThan b And c');
  });

  it('applies or below and', () => {
    expect(sourceOf(expressionOf('a or b and c'))).toBe('a Or b And c');
  });

  it('makes concatenation right associative', () => {
    expect(sourceOf(expressionOf('a .. b .. c'))).toBe(
      'a Concatenate b Concatenate c'
    );
  });

  it('makes power right associative', () => {
    expect(sourceOf(expressionOf('2 ^ 3 ^ 4'))).toBe('2 Power 3 Power 4');
  });

  it('binds power tighter than unary minus', () => {
    const expression = expressionOf('-2 ^ 2');

    expect(expression).toBeInstanceOf(UnaryExpression);
    expect(sourceOf((expression as UnaryExpression).operand)).toBe('2 Power 2');
  });

  it('binds unary operators tighter than comparison', () => {
    expect(sourceOf(expressionOf('not a == b'))).toBe('Not a Equals b');
  });

  it('keeps parentheses explicit', () => {
    expect(expressionOf('(1 + 2) * 3')).toBeInstanceOf(BinaryExpression);
    expect(sourceOf(expressionOf('(1 + 2) * 3'))).toBe('(1 Add 2) Multiply 3');
  });

  it('parses field access', () => {
    const expression = expressionOf('point.x');

    expect(expression).toBeInstanceOf(MemberExpression);
    expect((expression as MemberExpression).name).toBe('x');
  });

  it('parses index access', () => {
    expect(expressionOf('items[0]')).toBeInstanceOf(IndexExpression);
  });

  it('parses call chains', () => {
    const expression = expressionOf('compute(1, 2)');

    expect(expression).toBeInstanceOf(CallExpression);
    expect((expression as CallExpression).argumentsList).toHaveLength(2);
  });

  it('parses method calls', () => {
    const expression = expressionOf('value:add(1)');

    expect(expression).toBeInstanceOf(CallExpression);
    expect((expression as CallExpression).methodName).toBe('add');
  });

  it('parses call sugar with a string', () => {
    const expression = expressionOf('print "hello"');

    expect(expression).toBeInstanceOf(CallExpression);
    expect((expression as CallExpression).argumentsList[0]).toBeInstanceOf(
      StringLiteral
    );
  });

  it('parses table constructors', () => {
    const expression = expressionOf('{ x = 1, y = 2 }');

    expect(expression).toBeInstanceOf(TableExpression);
    expect((expression as TableExpression).fields).toHaveLength(2);
  });

  it('parses array constructors', () => {
    const expression = expressionOf('{ 1, 2, 3 }');

    expect(expression).toBeInstanceOf(ArrayExpression);
    expect((expression as ArrayExpression).elements).toHaveLength(3);
  });

  it('parses interpolated strings', () => {
    const expression = expressionOf('`a{b}c`');

    expect(expression.kind).toBe('InterpolatedStringExpression');
  });

  it('parses an interpolated string without placeholders', () => {
    const expression = expressionOf('`plain`');

    expect(expression.kind).toBe('InterpolatedStringExpression');
  });

  it('parses if expressions', () => {
    expect(expressionOf('if a then 1 else 2')).toBeInstanceOf(IfExpression);
  });

  it('parses anonymous functions', () => {
    expect(sourceOf(expressionOf('function(x) return x end'))).toBe('function');
  });
});

describe('Parser statements', () => {
  it('parses a local declaration with a type', () => {
    const statement = firstStatement('local count: number = 1');

    expect(statement).toBeInstanceOf(LocalStatement);
    expect((statement as LocalStatement).typeAnnotation).toBeInstanceOf(
      NamedType
    );
    expect(statementSource(statement)).toBe('1');
  });

  it('parses a local declaration without an initializer', () => {
    expect(
      (firstStatement('local count') as LocalStatement).initializer
    ).toBeNull();
  });

  it('parses a const declaration', () => {
    const statement = firstStatement('const limit = 10');

    expect(statement).toBeInstanceOf(ConstStatement);
    expect(statementSource(statement)).toBe('10');
  });

  it('parses an assignment', () => {
    expect(firstStatement('count = 1')).toBeInstanceOf(AssignmentStatement);
  });

  it('parses a compound assignment', () => {
    const statement = firstStatement('count += 1') as AssignmentStatement;

    expect(statement.value).toBeInstanceOf(BinaryExpression);
    expect((statement.value as BinaryExpression).operator).toBe('Add');
  });

  it('rejects compound assignment on a call result', () => {
    const result = parse('make().value += 1');

    expect(result.hasErrors).toBe(true);
  });

  it('parses a call statement', () => {
    expect(firstStatement('print(1)')).toBeInstanceOf(ExpressionStatement);
  });

  it('parses if, elseif and else', () => {
    const statement = firstStatement(
      'if a then print(1) elseif b then print(2) else print(3) end'
    ) as IfStatement;

    expect(statement.clauses).toHaveLength(2);
    expect(statement.elseBody).not.toBeNull();
  });

  it('parses while loops', () => {
    expect(firstStatement('while a do print(1) end')).toBeInstanceOf(
      WhileStatement
    );
  });

  it('parses repeat loops', () => {
    expect(firstStatement('repeat print(1) until a')).toBeInstanceOf(
      RepeatStatement
    );
  });

  it('parses numeric for loops', () => {
    const statement = firstStatement('for index = 1, 10 do print(index) end');

    expect(statement).toBeInstanceOf(NumericForStatement);
    expect((statement as NumericForStatement).step).toBeNull();
  });

  it('parses numeric for loops with a step', () => {
    const statement = firstStatement(
      'for index = 10, 1, -1 do print(index) end'
    ) as NumericForStatement;

    expect(statement.step).not.toBeNull();
  });

  it('parses function declarations', () => {
    const statement = firstStatement(
      'function add(left: number, right: number): number return left + right end'
    ) as FunctionDeclaration;

    expect(statement.name).toBe('add');
    expect(statement.parameters).toHaveLength(2);
    expect(statement.isLocal).toBe(false);
  });

  it('parses local function declarations', () => {
    const statement = firstStatement(
      'local function identity(value) return value end'
    ) as FunctionDeclaration;

    expect(statement.isLocal).toBe(true);
  });

  it('parses return statements', () => {
    const statement = firstStatement('return 1');

    expect(statement).toBeInstanceOf(ReturnStatement);
    expect((statement as ReturnStatement).value).not.toBeNull();
  });

  it('parses empty return statements', () => {
    expect((firstStatement('return') as ReturnStatement).value).toBeNull();
  });

  it('parses nested blocks', () => {
    const statement = firstStatement('do local value = 1 end');

    expect(statement.kind).toBe('DoStatement');
  });
});

describe('Parser types', () => {
  it('parses a union type', () => {
    const statement = firstStatement('local value: number | string = 1');

    expect((statement as LocalStatement).typeAnnotation).toBeInstanceOf(
      UnionType
    );
  });

  it('parses an optional type', () => {
    const statement = firstStatement('local value: number? = null');

    expect((statement as LocalStatement).typeAnnotation).toBeInstanceOf(
      OptionalType
    );
  });

  it('parses a table type', () => {
    const statement = firstStatement(
      'local point: { x: number, y: number } = { x = 1, y = 2 }'
    );
    const annotation = (statement as LocalStatement).typeAnnotation;

    expect(annotation?.kind).toBe('TableType');
  });

  it('parses an array type', () => {
    const statement = firstStatement('local values: { number } = { 1 }');

    expect((statement as LocalStatement).typeAnnotation?.kind).toBe(
      'ArrayType'
    );
  });

  it('parses a function type', () => {
    const statement = firstStatement(
      'local callback: (number, number) -> number = function(a, b) return a + b end'
    );

    expect((statement as LocalStatement).typeAnnotation?.kind).toBe(
      'FunctionType'
    );
  });
});

describe('Parser diagnostics', () => {
  it('reports a missing end', () => {
    const result = parse('if a then print(1)');

    expect(result.hasErrors).toBe(true);
  });

  it('reports a missing initializer in const', () => {
    const result = parse('const value');

    expect(result.hasErrors).toBe(true);
  });

  it('reports an invalid statement', () => {
    const result = parse('=');

    expect(result.hasErrors).toBe(true);
  });

  it('reports a bare expression that is not a call', () => {
    const result = parse('1 + 2');

    expect(result.hasErrors).toBe(true);
  });

  it('recovers and keeps parsing after an error', () => {
    const result = parse('1 + 2\nprint(1)');

    expect(result.program.body.statements).toHaveLength(2);
  });

  it('parses an empty program', () => {
    const result = parse('');

    expect(result.hasErrors).toBe(false);
    expect(result.program.body.statements).toHaveLength(0);
  });
});

describe('Parser spans', () => {
  it('records the span of a statement', () => {
    const statement = firstStatement('local value = 1');

    expect(statement.span.start.line).toBe(1);
    expect(statement.span.start.column).toBe(1);
    expect(statement.span.end.column).toBe(16);
  });

  it('records spans across lines', () => {
    const result = parse('local a = 1\nlocal b = 2');
    const second = result.program.body.statements[1];

    expect(second?.span.start.line).toBe(2);
  });
});

void ParenthesizedExpression;
