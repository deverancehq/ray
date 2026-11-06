import {
  ArrayType,
  FunctionType,
  NilType,
  RayType,
  RecordType,
  UnionType,
  UnknownType,
  unknownType,
} from './RayType.js';

export class TypeRelations {
  public isAssignable(source: RayType, target: RayType): boolean {
    if (source instanceof UnknownType || target instanceof UnknownType) {
      return true;
    }

    if (source.equals(target)) {
      return true;
    }

    if (target instanceof UnionType) {
      return target.members.some((member) => this.isAssignable(source, member));
    }

    if (source instanceof UnionType) {
      return source.members.every((member) =>
        this.isAssignable(member, target)
      );
    }

    if (target instanceof RecordType && source instanceof RecordType) {
      return this.isStructurallyAssignable(source, target);
    }

    if (target instanceof ArrayType && source instanceof ArrayType) {
      return this.isAssignable(source.element, target.element);
    }

    if (target instanceof FunctionType && source instanceof FunctionType) {
      return this.isFunctionAssignable(source, target);
    }

    return false;
  }

  public unionOf(types: readonly RayType[]): RayType {
    const flattened: RayType[] = [];

    for (const type of types) {
      if (type instanceof UnionType) {
        flattened.push(...type.members);
        continue;
      }

      flattened.push(type);
    }

    const unique: RayType[] = [];

    for (const type of flattened) {
      if (!unique.some((candidate) => candidate.equals(type))) {
        unique.push(type);
      }
    }

    const present = unique.filter((type) => !(type instanceof UnknownType));

    if (present.length === 0) {
      return unknownType;
    }

    if (present.length === 1) {
      return present[0] ?? unknownType;
    }

    return new UnionType(present);
  }

  public withoutNil(type: RayType): RayType {
    if (!(type instanceof UnionType)) {
      return type instanceof NilType ? unknownType : type;
    }

    const remaining = type.members.filter(
      (member) => !(member instanceof NilType)
    );

    return this.unionOf(remaining);
  }

  public includesNil(type: RayType): boolean {
    if (type instanceof NilType) {
      return true;
    }

    return type instanceof UnionType
      ? type.members.some((member) => member instanceof NilType)
      : false;
  }

  public canCompare(left: RayType, right: RayType): boolean {
    if (left instanceof UnknownType || right instanceof UnknownType) {
      return true;
    }

    return (
      left.equals(right) ||
      this.isAssignable(left, right) ||
      this.isAssignable(right, left)
    );
  }

  private isStructurallyAssignable(
    source: RecordType,
    target: RecordType
  ): boolean {
    for (const [fieldName, targetType] of target.fields) {
      const sourceType = source.fields.get(fieldName);

      if (
        sourceType === undefined ||
        !this.isAssignable(sourceType, targetType)
      ) {
        return false;
      }
    }

    return true;
  }

  private isFunctionAssignable(
    source: FunctionType,
    target: FunctionType
  ): boolean {
    if (source.parameters.length !== target.parameters.length) {
      return false;
    }

    const parametersMatch = target.parameters.every(
      (targetParameter, index) => {
        const sourceParameter = source.parameters[index] ?? unknownType;
        return this.isAssignable(targetParameter, sourceParameter);
      }
    );

    return (
      parametersMatch && this.isAssignable(source.returnType, target.returnType)
    );
  }
}

export const typeRelations = new TypeRelations();

export const isNilType = (type: RayType): boolean => type instanceof NilType;
