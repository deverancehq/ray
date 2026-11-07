export abstract class RayType {
  public abstract readonly name: string;

  public abstract equals(other: RayType): boolean;

  public toString(): string {
    return this.name;
  }
}

export class NumberType extends RayType {
  public readonly name = 'number';

  public equals(other: RayType): boolean {
    return other instanceof NumberType;
  }
}

export class StringType extends RayType {
  public readonly name = 'string';

  public equals(other: RayType): boolean {
    return other instanceof StringType;
  }
}

export class BooleanType extends RayType {
  public readonly name = 'boolean';

  public equals(other: RayType): boolean {
    return other instanceof BooleanType;
  }
}

export class NullType extends RayType {
  public readonly name = 'null';

  public equals(other: RayType): boolean {
    return other instanceof NullType;
  }
}

export class UnknownType extends RayType {
  public readonly name = 'unknown';

  public equals(_other: RayType): boolean {
    return false;
  }
}

export class ArrayType extends RayType {
  public readonly name = 'array';

  constructor(public readonly element: RayType) {
    super();
  }

  public override toString(): string {
    return `{ ${this.element.toString()} }`;
  }

  public equals(other: RayType): boolean {
    return other instanceof ArrayType && this.element.equals(other.element);
  }
}

export class RecordType extends RayType {
  public readonly name = 'record';

  constructor(public readonly fields: ReadonlyMap<string, RayType>) {
    super();
  }

  public override toString(): string {
    if (this.fields.size === 0) {
      return '{}';
    }

    const entries = [...this.fields.entries()].map(
      ([fieldName, fieldType]) => `${fieldName}: ${fieldType.toString()}`
    );

    return `{ ${entries.join(', ')} }`;
  }

  public equals(other: RayType): boolean {
    if (
      !(other instanceof RecordType) ||
      other.fields.size !== this.fields.size
    ) {
      return false;
    }

    return [...this.fields.entries()].every(([fieldName, fieldType]) => {
      const otherType = other.fields.get(fieldName);
      return otherType !== undefined && fieldType.equals(otherType);
    });
  }
}

export class FunctionType extends RayType {
  public readonly name = 'function';

  constructor(
    public readonly parameters: readonly RayType[],
    public readonly returnType: RayType
  ) {
    super();
  }

  public override toString(): string {
    const parameters = this.parameters
      .map((parameter) => parameter.toString())
      .join(', ');
    return `(${parameters}) -> ${this.returnType.toString()}`;
  }

  public equals(other: RayType): boolean {
    if (!(other instanceof FunctionType)) {
      return false;
    }

    if (this.parameters.length !== other.parameters.length) {
      return false;
    }

    const parametersMatch = this.parameters.every((parameter, index) =>
      parameter.equals(other.parameters[index] ?? unknownType)
    );

    return parametersMatch && this.returnType.equals(other.returnType);
  }
}

export class UnionType extends RayType {
  public readonly name = 'union';

  constructor(public readonly members: readonly RayType[]) {
    super();
  }

  public override toString(): string {
    const names = this.members.map((member) => member.toString());
    return [...new Set(names)].join(' | ');
  }

  public equals(other: RayType): boolean {
    if (
      !(other instanceof UnionType) ||
      other.members.length !== this.members.length
    ) {
      return false;
    }

    return this.members.every((member) =>
      other.members.some((candidate) => member.equals(candidate))
    );
  }
}

export const numberType = new NumberType();
export const stringType = new StringType();
export const booleanType = new BooleanType();
export const nullType = new NullType();
export const unknownType = new UnknownType();
