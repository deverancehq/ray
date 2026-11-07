import { SourceSpan } from '@ray/syntax';

import type { Block } from './Block.js';
import type { Expression } from './Expression.js';
import type { TypeNode } from './TypeNode.js';

export class ImportBinding {
  constructor(
    public readonly exportName: string,
    public readonly localName: string
  ) {}
}

export class TypeAliasStatement {
  public readonly kind = 'TypeAliasStatement';

  constructor(
    public readonly name: string,
    public readonly type: TypeNode,
    public readonly span: SourceSpan
  ) {}
}

export class ImportStatement {
  public readonly kind = 'ImportStatement';

  constructor(
    public readonly bindings: readonly ImportBinding[],
    public readonly modulePath: string,
    public readonly span: SourceSpan
  ) {}
}

export class LocalStatement {
  public readonly kind = 'LocalStatement';

  constructor(
    public readonly name: string,
    public readonly typeAnnotation: TypeNode | null,
    public readonly initializer: Expression | null,
    public readonly span: SourceSpan
  ) {}
}

export class ConstStatement {
  public readonly kind = 'ConstStatement';

  constructor(
    public readonly name: string,
    public readonly typeAnnotation: TypeNode | null,
    public readonly initializer: Expression,
    public readonly span: SourceSpan,
    public readonly isExported: boolean = false
  ) {}
}

export class AssignmentStatement {
  public readonly kind = 'AssignmentStatement';

  constructor(
    public readonly target: Expression,
    public readonly value: Expression,
    public readonly span: SourceSpan
  ) {}
}

export class ExpressionStatement {
  public readonly kind = 'ExpressionStatement';

  constructor(
    public readonly expression: Expression,
    public readonly span: SourceSpan
  ) {}
}

export class IfClause {
  constructor(
    public readonly condition: Expression,
    public readonly body: Block
  ) {}
}

export class IfStatement {
  public readonly kind = 'IfStatement';

  constructor(
    public readonly clauses: readonly IfClause[],
    public readonly elseBody: Block | null,
    public readonly span: SourceSpan
  ) {}
}

export class WhileStatement {
  public readonly kind = 'WhileStatement';

  constructor(
    public readonly condition: Expression,
    public readonly body: Block,
    public readonly span: SourceSpan
  ) {}
}

export class RepeatStatement {
  public readonly kind = 'RepeatStatement';

  constructor(
    public readonly body: Block,
    public readonly condition: Expression,
    public readonly span: SourceSpan
  ) {}
}

export class NumericForStatement {
  public readonly kind = 'NumericForStatement';

  constructor(
    public readonly name: string,
    public readonly typeAnnotation: TypeNode | null,
    public readonly start: Expression,
    public readonly end: Expression,
    public readonly step: Expression | null,
    public readonly body: Block,
    public readonly span: SourceSpan
  ) {}
}

export class DoStatement {
  public readonly kind = 'DoStatement';

  constructor(
    public readonly body: Block,
    public readonly span: SourceSpan
  ) {}
}

export class FunctionDeclaration {
  public readonly kind = 'FunctionDeclaration';

  constructor(
    public readonly name: string,
    public readonly parameters: readonly FunctionParameterDeclaration[],
    public readonly returnType: TypeNode | null,
    public readonly body: Block,
    public readonly isLocal: boolean,
    public readonly span: SourceSpan,
    public readonly isExported: boolean = false
  ) {}
}

export class FunctionParameterDeclaration {
  constructor(
    public readonly name: string,
    public readonly typeAnnotation: TypeNode | null
  ) {}
}

export class ReturnStatement {
  public readonly kind = 'ReturnStatement';

  constructor(
    public readonly value: Expression | null,
    public readonly span: SourceSpan
  ) {}
}

export class BreakStatement {
  public readonly kind = 'BreakStatement';

  constructor(public readonly span: SourceSpan) {}
}

export class ContinueStatement {
  public readonly kind = 'ContinueStatement';

  constructor(public readonly span: SourceSpan) {}
}

export type Statement =
  | TypeAliasStatement
  | ImportStatement
  | LocalStatement
  | ConstStatement
  | AssignmentStatement
  | ExpressionStatement
  | IfStatement
  | WhileStatement
  | RepeatStatement
  | NumericForStatement
  | DoStatement
  | FunctionDeclaration
  | ReturnStatement
  | BreakStatement
  | ContinueStatement;
