import { SourceSpan } from '@ray/syntax';

export class NamedType {
  public readonly kind = 'NamedType';

  constructor(
    public readonly name: string,
    public readonly span: SourceSpan
  ) {}
}

export class ArrayType {
  public readonly kind = 'ArrayType';

  constructor(
    public readonly element: TypeNode,
    public readonly span: SourceSpan
  ) {}
}

export class TableTypeField {
  constructor(
    public readonly name: string,
    public readonly type: TypeNode
  ) {}
}

export class TableType {
  public readonly kind = 'TableType';

  constructor(
    public readonly fields: readonly TableTypeField[],
    public readonly span: SourceSpan
  ) {}
}

export class FunctionTypeParameter {
  constructor(
    public readonly name: string | null,
    public readonly type: TypeNode
  ) {}
}

export class FunctionType {
  public readonly kind = 'FunctionType';

  constructor(
    public readonly parameters: readonly FunctionTypeParameter[],
    public readonly returnType: TypeNode,
    public readonly span: SourceSpan
  ) {}
}

export class UnionType {
  public readonly kind = 'UnionType';

  constructor(
    public readonly members: readonly TypeNode[],
    public readonly span: SourceSpan
  ) {}
}

export class OptionalType {
  public readonly kind = 'OptionalType';

  constructor(
    public readonly inner: TypeNode,
    public readonly span: SourceSpan
  ) {}
}

export class LiteralType {
  public readonly kind = 'LiteralType';

  constructor(
    public readonly value: string | number | boolean,
    public readonly span: SourceSpan
  ) {}
}

export type TypeNode =
  | NamedType
  | ArrayType
  | TableType
  | FunctionType
  | UnionType
  | OptionalType
  | LiteralType;
