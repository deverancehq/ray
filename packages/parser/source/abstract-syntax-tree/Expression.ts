import { SourceSpan } from '@ray/syntax';

import type { Block } from './Block.js';
import type { TypeNode } from './TypeNode.js';

export class NumberLiteral {
  public readonly kind = 'NumberLiteral';

  constructor(
    public readonly value: number,
    public readonly span: SourceSpan
  ) {}
}

export class StringLiteral {
  public readonly kind = 'StringLiteral';

  constructor(
    public readonly value: string,
    public readonly span: SourceSpan
  ) {}
}

export class BooleanLiteral {
  public readonly kind = 'BooleanLiteral';

  constructor(
    public readonly value: boolean,
    public readonly span: SourceSpan
  ) {}
}

export class NullLiteral {
  public readonly kind = 'NullLiteral';

  constructor(public readonly span: SourceSpan) {}
}

export class IdentifierExpression {
  public readonly kind = 'IdentifierExpression';

  constructor(
    public readonly name: string,
    public readonly span: SourceSpan
  ) {}
}

export type BinaryOperator =
  | 'Add'
  | 'Subtract'
  | 'Multiply'
  | 'Divide'
  | 'FloorDivide'
  | 'Modulo'
  | 'Power'
  | 'Concatenate'
  | 'LessThan'
  | 'LessThanEquals'
  | 'GreaterThan'
  | 'GreaterThanEquals'
  | 'Equals'
  | 'NotEquals'
  | 'And'
  | 'Or';

export class BinaryExpression {
  public readonly kind = 'BinaryExpression';

  constructor(
    public readonly operator: BinaryOperator,
    public readonly left: Expression,
    public readonly right: Expression,
    public readonly span: SourceSpan
  ) {}
}

export type UnaryOperator = 'Negate' | 'Not' | 'Length';

export class UnaryExpression {
  public readonly kind = 'UnaryExpression';

  constructor(
    public readonly operator: UnaryOperator,
    public readonly operand: Expression,
    public readonly span: SourceSpan
  ) {}

  public get operatorSpan(): SourceSpan {
    return this.operand.span;
  }
}

export class CallExpression {
  public readonly kind = 'CallExpression';

  constructor(
    public readonly callee: Expression,
    public readonly argumentsList: readonly Expression[],
    public readonly methodName: string | null,
    public readonly span: SourceSpan
  ) {}
}

export class MemberExpression {
  public readonly kind = 'MemberExpression';

  constructor(
    public readonly target: Expression,
    public readonly name: string,
    public readonly span: SourceSpan
  ) {}
}

export class IndexExpression {
  public readonly kind = 'IndexExpression';

  constructor(
    public readonly target: Expression,
    public readonly index: Expression,
    public readonly span: SourceSpan
  ) {}
}

export class InterpolatedStringExpression {
  public readonly kind = 'InterpolatedStringExpression';

  constructor(
    public readonly parts: readonly (string | Expression)[],
    public readonly span: SourceSpan
  ) {}
}

export class TableField {
  constructor(
    public readonly name: string,
    public readonly value: Expression
  ) {}
}

export class TableExpression {
  public readonly kind = 'TableExpression';

  constructor(
    public readonly fields: readonly TableField[],
    public readonly span: SourceSpan
  ) {}
}

export class ArrayExpression {
  public readonly kind = 'ArrayExpression';

  constructor(
    public readonly elements: readonly Expression[],
    public readonly span: SourceSpan
  ) {}
}

export class FunctionParameter {
  constructor(
    public readonly name: string,
    public readonly typeAnnotation: TypeNode | null
  ) {}
}

export class FunctionExpression {
  public readonly kind = 'FunctionExpression';

  constructor(
    public readonly parameters: readonly FunctionParameter[],
    public readonly returnType: TypeNode | null,
    public readonly body: Block,
    public readonly span: SourceSpan
  ) {}
}

export class IfExpression {
  public readonly kind = 'IfExpression';

  constructor(
    public readonly condition: Expression,
    public readonly thenExpression: Expression,
    public readonly elseExpression: Expression,
    public readonly span: SourceSpan
  ) {}
}

export class ParenthesizedExpression {
  public readonly kind = 'ParenthesizedExpression';

  constructor(
    public readonly inner: Expression,
    public readonly span: SourceSpan
  ) {}
}

export type Expression =
  | NumberLiteral
  | StringLiteral
  | BooleanLiteral
  | NullLiteral
  | IdentifierExpression
  | BinaryExpression
  | UnaryExpression
  | CallExpression
  | MemberExpression
  | IndexExpression
  | TableExpression
  | InterpolatedStringExpression
  | ArrayExpression
  | FunctionExpression
  | IfExpression
  | ParenthesizedExpression;
