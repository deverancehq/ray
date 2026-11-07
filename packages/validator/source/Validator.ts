import {
  Diagnostic,
  DiagnosticBag,
  SourcePosition,
  SourceSpan,
} from '@ray/syntax';
import {
  ArrayExpression,
  AssignmentStatement,
  BinaryExpression,
  Block,
  BreakStatement,
  CallExpression,
  ConstStatement,
  ContinueStatement,
  Expression,
  FunctionDeclaration,
  FunctionExpression,
  IdentifierExpression,
  IfExpression,
  IfStatement,
  IndexExpression,
  InterpolatedStringExpression,
  LocalStatement,
  MemberExpression,
  NullLiteral,
  NumberLiteral,
  NumericForStatement,
  ParenthesizedExpression,
  Program,
  RepeatStatement,
  ReturnStatement,
  Statement,
  TableExpression,
  TypeAliasStatement,
  TypeNode,
  WhileStatement,
} from '@ray/parser';

import {
  ArrayType,
  BooleanType,
  FunctionType,
  RayType,
  RecordType,
  UnionType,
  UnknownType,
  booleanType,
  nullType,
  numberType,
  stringType,
  unknownType,
} from './type/RayType.js';
import { typeRelations } from './type/TypeRelations.js';

const builtinTypeNames = new Set(['number', 'string', 'boolean', 'null']);

const builtinSpan = new SourceSpan(
  new SourcePosition(0, 0, 0),
  new SourcePosition(0, 0, 0)
);

type SymbolKind = 'let' | 'const' | 'parameter' | 'loop' | 'builtin';

class VariableSymbol {
  constructor(
    public readonly name: string,
    public type: RayType,
    public readonly kind: SymbolKind,
    public readonly isMutable: boolean,
    public readonly isConstant: boolean
  ) {}
}

class FunctionContext {
  public readonly returns: RayType[] = [];

  public constructor(
    public readonly name: string,
    public readonly declaredReturnType: RayType | null
  ) {}
}

export class ValidatorResult {
  constructor(
    public readonly program: Program,
    public readonly diagnostics: readonly Diagnostic[],
    public readonly expressionTypes: ReadonlyMap<Expression, RayType>,
    public readonly exports: ReadonlyMap<string, RayType> = new Map(),
    public readonly declarationTypes: ReadonlyMap<
      Statement,
      RayType
    > = new Map(),
    public readonly parameterTypes: ReadonlyMap<
      Statement | Expression,
      readonly RayType[]
    > = new Map(),
    public readonly returnTypes: ReadonlyMap<
      Statement | Expression,
      RayType
    > = new Map()
  ) {}

  public get hasErrors(): boolean {
    return this.diagnostics.some(
      (diagnostic) => diagnostic.severity === 'error'
    );
  }
}

export class Validator {
  private readonly diagnostics = new DiagnosticBag();
  private readonly expressionTypes = new Map<Expression, RayType>();
  private readonly exports = new Map<string, RayType>();
  private readonly declarationTypes = new Map<Statement, RayType>();
  private readonly parameterTypes = new Map<
    Statement | Expression,
    readonly RayType[]
  >();
  private readonly returnTypes = new Map<Statement | Expression, RayType>();
  private readonly typeAliases = new Map<string, TypeNode>();
  private readonly resolvingAliases = new Set<string>();
  private readonly scopes: Map<string, VariableSymbol>[] = [];
  private readonly functionStack: FunctionContext[] = [];
  private loopDepth = 0;

  public validate(
    program: Program,
    importedSymbols: ReadonlyMap<string, RayType> = new Map()
  ): ValidatorResult {
    this.pushScope();
    this.declareBuiltins();

    for (const [name, type] of importedSymbols) {
      this.declare(
        new VariableSymbol(name, type, 'builtin', false, true),
        builtinSpan
      );
    }

    this.validateBlock(program.body);
    this.popScope();

    return new ValidatorResult(
      program,
      this.diagnostics.diagnostics,
      this.expressionTypes,
      this.exports,
      this.declarationTypes,
      this.parameterTypes,
      this.returnTypes
    );
  }

  private declareBuiltins(): void {
    this.declare(
      new VariableSymbol(
        'print',
        new FunctionType([unknownType], nullType),
        'builtin',
        false,
        true
      ),
      builtinSpan
    );
    this.declare(
      new VariableSymbol(
        'tostring',
        new FunctionType([unknownType], stringType),
        'builtin',
        false,
        true
      ),
      builtinSpan
    );
  }

  private validateTypeAlias(statement: TypeAliasStatement): void {
    if (this.scopes.length !== 1) {
      this.report(
        'Type aliases must be declared at the top level of a module.',
        statement.span
      );
      return;
    }

    if (builtinTypeNames.has(statement.name)) {
      this.report(
        `Cannot redefine the builtin type '${statement.name}'.`,
        statement.span
      );
      return;
    }

    if (this.typeAliases.has(statement.name)) {
      this.report(
        `Duplicate declaration of type '${statement.name}'.`,
        statement.span
      );
      return;
    }

    this.typeAliases.set(statement.name, statement.type);
    this.resolvingAliases.add(statement.name);
    this.resolveTypeNode(statement.type);
    this.resolvingAliases.delete(statement.name);
  }

  private validateBlock(block: Block): void {
    for (const statement of block.statements) {
      this.validateStatement(statement);
    }
  }

  private validateStatement(statement: Statement): void {
    switch (statement.kind) {
      case 'LocalStatement':
        this.validateLocalStatement(statement);
        return;
      case 'ConstStatement':
        this.validateConstStatement(statement);
        return;
      case 'AssignmentStatement':
        this.validateAssignmentStatement(statement);
        return;
      case 'ExpressionStatement':
        this.validateExpression(statement.expression);
        return;
      case 'IfStatement':
        this.validateIfStatement(statement);
        return;
      case 'WhileStatement':
        this.validateWhileStatement(statement);
        return;
      case 'RepeatStatement':
        this.validateRepeatStatement(statement);
        return;
      case 'NumericForStatement':
        this.validateNumericForStatement(statement);
        return;
      case 'DoStatement':
        this.pushScope();
        this.validateBlock(statement.body);
        this.popScope();
        return;
      case 'FunctionDeclaration':
        this.validateFunctionDeclaration(statement);
        return;
      case 'ImportStatement':
        return;
      case 'TypeAliasStatement':
        this.validateTypeAlias(statement);
        return;
      case 'ReturnStatement':
        this.validateReturnStatement(statement);
        return;
      case 'BreakStatement':
      case 'ContinueStatement':
        this.validateLoopControl(statement);
        return;
    }
  }

  private validateLocalStatement(statement: LocalStatement): void {
    const declaredType =
      statement.typeAnnotation === null
        ? null
        : this.resolveTypeNode(statement.typeAnnotation);

    if (statement.initializer === null) {
      if (declaredType === null) {
        this.report(
          `Cannot infer the type of '${statement.name}': add a type annotation or an initializer.`,
          statement.span
        );
        this.declare(
          new VariableSymbol(statement.name, unknownType, 'let', true, false),
          statement.span
        );
        return;
      }

      this.declare(
        new VariableSymbol(statement.name, declaredType, 'let', true, false),
        statement.span
      );
      return;
    }

    const initializerType = this.validateExpression(statement.initializer);

    if (declaredType !== null) {
      this.checkAssignable(
        initializerType,
        declaredType,
        statement.initializer.span,
        statement.name
      );
    }

    this.declare(
      new VariableSymbol(
        statement.name,
        declaredType ?? initializerType,
        'let',
        true,
        false
      ),
      statement.span
    );
  }

  private validateConstStatement(statement: ConstStatement): void {
    const declaredType =
      statement.typeAnnotation === null
        ? null
        : this.resolveTypeNode(statement.typeAnnotation);
    const initializerType = this.validateExpression(statement.initializer);

    if (declaredType !== null) {
      this.checkAssignable(
        initializerType,
        declaredType,
        statement.initializer.span,
        statement.name
      );
    }

    this.declare(
      new VariableSymbol(
        statement.name,
        declaredType ?? initializerType,
        'const',
        false,
        true
      ),
      statement.span
    );
    this.collectExport(
      statement.name,
      declaredType ?? initializerType,
      statement.isExported
    );
  }

  private validateAssignmentStatement(statement: AssignmentStatement): void {
    const valueType = this.validateExpression(statement.value);
    const target = statement.target;

    if (target.kind === 'IdentifierExpression') {
      const symbol = this.resolve(target.name);

      if (symbol === null) {
        this.report(`Unknown name '${target.name}'.`, target.span);
        return;
      }

      if (!symbol.isMutable) {
        this.report(
          `Cannot assign to ${this.describeSymbol(symbol)} '${target.name}'.`,
          target.span
        );
        return;
      }

      this.checkAssignable(
        valueType,
        symbol.type,
        statement.value.span,
        symbol.name
      );
      return;
    }

    if (target.kind === 'MemberExpression') {
      const targetType = this.validateExpression(target.target);

      if (!(targetType instanceof RecordType)) {
        this.report(
          `Cannot assign to field '${target.name}' on a value of type ${targetType.toString()}.`,
          target.span
        );
        return;
      }

      const fieldType = targetType.fields.get(target.name);

      if (fieldType === undefined) {
        this.report(
          `Type ${targetType.toString()} has no field '${target.name}'.`,
          target.span
        );
        return;
      }

      this.checkAssignable(
        valueType,
        fieldType,
        statement.value.span,
        target.name
      );
      this.expressionTypes.set(target, fieldType);
      return;
    }

    if (target.kind === 'IndexExpression') {
      const targetType = this.validateExpression(target.target);
      const indexType = this.validateExpression(target.index);

      if (!(targetType instanceof ArrayType)) {
        this.report(
          `Cannot assign through an index on a value of type ${targetType.toString()}.`,
          target.span
        );
        return;
      }

      if (
        !(indexType instanceof UnknownType) &&
        !indexType.equals(numberType)
      ) {
        this.report('Array indices must be numbers.', target.index.span);
      }

      this.checkAssignable(
        valueType,
        targetType.element,
        statement.value.span,
        'array element'
      );
      return;
    }

    this.report('Invalid assignment target.', target.span);
  }

  private validateIfStatement(statement: IfStatement): void {
    for (const clause of statement.clauses) {
      this.validateBooleanCondition(clause.condition);
      this.pushScope();
      this.validateBlock(clause.body);
      this.popScope();
    }

    if (statement.elseBody !== null) {
      this.pushScope();
      this.validateBlock(statement.elseBody);
      this.popScope();
    }
  }

  private validateWhileStatement(statement: WhileStatement): void {
    this.validateBooleanCondition(statement.condition);
    this.loopDepth += 1;
    this.pushScope();
    this.validateBlock(statement.body);
    this.popScope();
    this.loopDepth -= 1;
  }

  private validateRepeatStatement(statement: RepeatStatement): void {
    this.loopDepth += 1;
    this.pushScope();
    this.validateBlock(statement.body);
    this.validateBooleanCondition(statement.condition);
    this.popScope();
    this.loopDepth -= 1;
  }

  private validateNumericForStatement(statement: NumericForStatement): void {
    const startType = this.validateExpression(statement.start);
    const endType = this.validateExpression(statement.end);

    this.expectNumber(
      startType,
      statement.start.span,
      'the initial value of the for loop'
    );
    this.expectNumber(endType, statement.end.span, 'the limit of the for loop');

    if (statement.step !== null) {
      const stepType = this.validateExpression(statement.step);
      this.expectNumber(
        stepType,
        statement.step.span,
        'the step of the for loop'
      );
    }

    const declaredType =
      statement.typeAnnotation === null
        ? numberType
        : this.resolveTypeNode(statement.typeAnnotation);

    this.declarationTypes.set(statement, declaredType);
    this.loopDepth += 1;
    this.pushScope();
    this.declare(
      new VariableSymbol(statement.name, declaredType, 'loop', false, false),
      statement.span
    );
    this.validateBlock(statement.body);
    this.popScope();
    this.loopDepth -= 1;
  }

  private validateFunctionDeclaration(statement: FunctionDeclaration): void {
    const symbol = new VariableSymbol(
      statement.name,
      unknownType,
      'let',
      false,
      statement.isLocal
    );
    this.declare(symbol, statement.span);

    const parameterTypes = statement.parameters.map((parameter) =>
      parameter.typeAnnotation === null
        ? unknownType
        : this.resolveTypeNode(parameter.typeAnnotation)
    );
    const declaredReturnType =
      statement.returnType === null
        ? null
        : this.resolveTypeNode(statement.returnType);

    const resolvedParameters = statement.parameters.map((parameter, index) => ({
      name: parameter.name,
      type: parameterTypes[index] ?? unknownType,
    }));
    this.parameterTypes.set(
      statement,
      resolvedParameters.map((parameter) => parameter.type)
    );
    symbol.type = this.validateFunctionBody(
      statement.name,
      resolvedParameters,
      declaredReturnType,
      statement.body
    );
    this.returnTypes.set(
      statement,
      symbol.type instanceof FunctionType ? symbol.type.returnType : unknownType
    );
    this.collectExport(statement.name, symbol.type, statement.isExported);
  }

  private validateFunctionBody(
    name: string,
    parameters: readonly { name: string; type: RayType }[],
    declaredReturnType: RayType | null,
    body: Block
  ): FunctionType {
    const parameterTypes = parameters.map((parameter) => parameter.type);
    const context = new FunctionContext(name, declaredReturnType);

    this.functionStack.push(context);
    const surroundingLoopDepth = this.loopDepth;
    this.loopDepth = 0;
    this.pushScope();

    parameters.forEach((parameter, index) => {
      this.declare(
        new VariableSymbol(
          parameter.name,
          parameterTypes[index] ?? unknownType,
          'parameter',
          false,
          false
        ),
        builtinSpan
      );
    });

    this.validateBlock(body);
    this.popScope();
    this.loopDepth = surroundingLoopDepth;
    this.functionStack.pop();

    const returnType =
      declaredReturnType ??
      (context.returns.length === 0
        ? nullType
        : typeRelations.unionOf(context.returns));

    return new FunctionType(parameterTypes, returnType);
  }

  private validateReturnStatement(statement: ReturnStatement): void {
    const context = this.functionStack[this.functionStack.length - 1];

    if (context === undefined) {
      this.report("Cannot use 'return' outside a function.", statement.span);
      return;
    }

    const valueType =
      statement.value === null
        ? nullType
        : this.validateExpression(statement.value);

    if (context.declaredReturnType !== null) {
      this.checkAssignable(
        valueType,
        context.declaredReturnType,
        statement.span,
        `the return value of '${context.name}'`
      );
      return;
    }

    context.returns.push(valueType);
  }

  private validateLoopControl(
    statement: BreakStatement | ContinueStatement
  ): void {
    if (this.loopDepth === 0) {
      const keyword =
        statement.kind === 'BreakStatement' ? 'break' : 'continue';
      this.report(`Cannot use '${keyword}' outside a loop.`, statement.span);
    }
  }

  private validateBooleanCondition(expression: Expression): void {
    const type = this.validateExpression(expression);

    if (!(type instanceof UnknownType) && !(type instanceof BooleanType)) {
      this.report(
        `Expected a boolean condition, found ${type.toString()}.`,
        expression.span
      );
    }
  }

  private validateExpression(expression: Expression): RayType {
    const type = this.inferExpression(expression);
    this.expressionTypes.set(expression, type);
    return type;
  }

  private inferExpression(expression: Expression): RayType {
    switch (expression.kind) {
      case 'NumberLiteral':
        return this.inferNumberLiteral(expression);
      case 'StringLiteral':
        return stringType;
      case 'BooleanLiteral':
        return booleanType;
      case 'NullLiteral':
        return this.inferNullLiteral(expression);
      case 'IdentifierExpression':
        return this.inferIdentifier(expression);
      case 'BinaryExpression':
        return this.inferBinaryExpression(expression);
      case 'UnaryExpression':
        return this.inferUnaryExpression(expression);
      case 'CallExpression':
        return this.inferCallExpression(expression);
      case 'MemberExpression':
        return this.inferMemberExpression(expression);
      case 'IndexExpression':
        return this.inferIndexExpression(expression);
      case 'InterpolatedStringExpression':
        return this.inferInterpolatedString(expression);
      case 'TableExpression':
        return this.inferTableExpression(expression);
      case 'ArrayExpression':
        return this.inferArrayExpression(expression);
      case 'FunctionExpression':
        return this.inferFunctionExpression(expression);
      case 'IfExpression':
        return this.inferIfExpression(expression);
      case 'ParenthesizedExpression':
        return this.inferParenthesizedExpression(expression);
    }
  }

  private inferNumberLiteral(_expression: NumberLiteral): RayType {
    return numberType;
  }

  private inferNullLiteral(_expression: NullLiteral): RayType {
    return nullType;
  }

  private inferIdentifier(expression: IdentifierExpression): RayType {
    const symbol = this.resolve(expression.name);

    if (symbol === null) {
      this.report(`Unknown name '${expression.name}'.`, expression.span);
      return unknownType;
    }

    return symbol.type;
  }

  private inferBinaryExpression(expression: BinaryExpression): RayType {
    const left = this.validateExpression(expression.left);
    const right = this.validateExpression(expression.right);

    switch (expression.operator) {
      case 'Add':
      case 'Subtract':
      case 'Multiply':
      case 'Divide':
      case 'FloorDivide':
      case 'Modulo':
      case 'Power':
        this.expectNumber(left, expression.left.span, 'the left operand');
        this.expectNumber(right, expression.right.span, 'the right operand');
        return numberType;
      case 'Concatenate':
        this.expectConcatenable(left, expression.left.span);
        this.expectConcatenable(right, expression.right.span);
        return stringType;
      case 'LessThan':
      case 'LessThanEquals':
      case 'GreaterThan':
      case 'GreaterThanEquals':
        if (!typeRelations.canCompare(left, right)) {
          this.report(
            `Cannot compare ${left.toString()} with ${right.toString()}.`,
            expression.span
          );
        }

        return booleanType;
      case 'Equals':
      case 'NotEquals':
        return booleanType;
      case 'And':
      case 'Or':
        this.expectBoolean(left, expression.left.span, 'the left operand');
        this.expectBoolean(right, expression.right.span, 'the right operand');
        return booleanType;
    }
  }

  private inferUnaryExpression(expression: {
    operator: 'Negate' | 'Not' | 'Length';
    operand: Expression;
  }): RayType {
    const operand = this.validateExpression(expression.operand);

    if (expression.operator === 'Negate') {
      this.expectNumber(operand, expression.operand.span, 'the operand');
      return numberType;
    }

    if (expression.operator === 'Not') {
      this.expectBoolean(operand, expression.operand.span, 'the operand');
      return booleanType;
    }

    if (operand instanceof ArrayType || operand.equals(stringType)) {
      return numberType;
    }

    if (!(operand instanceof UnknownType)) {
      this.report(
        `Cannot take the length of a value of type ${operand.toString()}.`,
        expression.operand.span
      );
    }

    return numberType;
  }

  private inferCallExpression(expression: CallExpression): RayType {
    const calleeType = this.validateExpression(expression.callee);

    if (expression.methodName !== null) {
      return this.inferMethodCall(expression, calleeType);
    }

    if (calleeType instanceof UnknownType) {
      expression.argumentsList.forEach((argument) =>
        this.validateExpression(argument)
      );
      return unknownType;
    }

    if (!(calleeType instanceof FunctionType)) {
      expression.argumentsList.forEach((argument) =>
        this.validateExpression(argument)
      );
      this.report(
        `Cannot call a value of type ${calleeType.toString()}.`,
        expression.callee.span
      );
      return unknownType;
    }

    this.checkArguments(
      expression.argumentsList,
      calleeType.parameters,
      expression.span
    );

    return calleeType.returnType;
  }

  private inferMethodCall(
    expression: CallExpression,
    receiverType: RayType
  ): RayType {
    const methodName = expression.methodName ?? '';

    if (receiverType instanceof UnknownType) {
      expression.argumentsList.forEach((argument) =>
        this.validateExpression(argument)
      );
      return unknownType;
    }

    const methodType =
      receiverType instanceof RecordType
        ? receiverType.fields.get(methodName)
        : undefined;

    if (!(methodType instanceof FunctionType)) {
      expression.argumentsList.forEach((argument) =>
        this.validateExpression(argument)
      );
      this.report(
        `Type ${receiverType.toString()} has no method '${methodName}'.`,
        expression.callee.span
      );
      return unknownType;
    }

    const receiverParameter = methodType.parameters[0];

    if (receiverParameter === undefined) {
      this.report(
        `Method '${methodName}' must accept the receiver as its first parameter.`,
        expression.span
      );
    } else {
      this.checkAssignable(
        receiverType,
        receiverParameter,
        expression.callee.span,
        'the receiver'
      );
    }

    const remainingParameters = methodType.parameters.slice(1);
    this.checkArguments(
      expression.argumentsList,
      remainingParameters,
      expression.span
    );

    return methodType.returnType;
  }

  private checkArguments(
    argumentsList: readonly Expression[],
    parameters: readonly RayType[],
    span: SourceSpan
  ): void {
    if (argumentsList.length !== parameters.length) {
      this.report(
        `Expected ${parameters.length} argument(s), found ${argumentsList.length}.`,
        span
      );
    }

    const limit = Math.min(argumentsList.length, parameters.length);

    for (let index = 0; index < limit; index += 1) {
      const argument = argumentsList[index];
      const parameter = parameters[index];

      if (argument === undefined || parameter === undefined) {
        continue;
      }

      const argumentType = this.validateExpression(argument);
      this.checkAssignable(
        argumentType,
        parameter,
        argument.span,
        `argument ${index + 1}`
      );
    }

    for (let index = limit; index < argumentsList.length; index += 1) {
      const argument = argumentsList[index];

      if (argument !== undefined) {
        this.validateExpression(argument);
      }
    }
  }

  private inferMemberExpression(expression: MemberExpression): RayType {
    const targetType = this.validateExpression(expression.target);

    if (targetType instanceof UnknownType) {
      return unknownType;
    }

    if (!(targetType instanceof RecordType)) {
      this.report(
        `Type ${targetType.toString()} has no field '${expression.name}'.`,
        expression.span
      );
      return unknownType;
    }

    const fieldType = targetType.fields.get(expression.name);

    if (fieldType === undefined) {
      this.report(
        `Type ${targetType.toString()} has no field '${expression.name}'.`,
        expression.span
      );
      return unknownType;
    }

    return fieldType;
  }

  private inferIndexExpression(expression: IndexExpression): RayType {
    const targetType = this.validateExpression(expression.target);
    const indexType = this.validateExpression(expression.index);

    if (targetType instanceof UnknownType) {
      return unknownType;
    }

    if (targetType instanceof ArrayType) {
      if (
        !(indexType instanceof UnknownType) &&
        !indexType.equals(numberType)
      ) {
        this.report('Array indices must be numbers.', expression.index.span);
      }

      return targetType.element;
    }

    if (
      targetType instanceof RecordType &&
      expression.index.kind === 'StringLiteral'
    ) {
      const fieldType = targetType.fields.get(expression.index.value);

      if (fieldType === undefined) {
        this.report(
          `Type ${targetType.toString()} has no field '${expression.index.value}'.`,
          expression.span
        );
        return unknownType;
      }

      return fieldType;
    }

    this.report(
      `Cannot index a value of type ${targetType.toString()}.`,
      expression.target.span
    );

    return unknownType;
  }

  private inferInterpolatedString(
    expression: InterpolatedStringExpression
  ): RayType {
    for (const part of expression.parts) {
      if (typeof part === 'string') {
        continue;
      }

      const partType = this.validateExpression(part);
      this.expectConcatenable(partType, part.span);
    }

    return stringType;
  }

  private inferTableExpression(expression: TableExpression): RayType {
    const fields = new Map<string, RayType>();

    for (const field of expression.fields) {
      const fieldType = this.validateExpression(field.value);

      if (fields.has(field.name)) {
        this.report(
          `Duplicate field '${field.name}' in table constructor.`,
          field.value.span
        );
        continue;
      }

      fields.set(field.name, fieldType);
    }

    return new RecordType(fields);
  }

  private inferArrayExpression(expression: ArrayExpression): RayType {
    if (expression.elements.length === 0) {
      return new ArrayType(unknownType);
    }

    const elementTypes = expression.elements.map((element) =>
      this.validateExpression(element)
    );
    const elementType = typeRelations.unionOf(elementTypes);

    if (elementType instanceof UnionType) {
      this.report(
        'Array elements must all have the same type; found ' +
          `${elementType.toString()}.`,
        expression.span
      );
    }

    return new ArrayType(elementType);
  }

  private inferFunctionExpression(expression: FunctionExpression): RayType {
    const parameters = expression.parameters.map((parameter) => ({
      name: parameter.name,
      type:
        parameter.typeAnnotation === null
          ? unknownType
          : this.resolveTypeNode(parameter.typeAnnotation),
    }));
    const declaredReturnType =
      expression.returnType === null
        ? null
        : this.resolveTypeNode(expression.returnType);

    this.parameterTypes.set(
      expression,
      parameters.map((parameter) => parameter.type)
    );

    const functionType = this.validateFunctionBody(
      'function',
      parameters,
      declaredReturnType,
      expression.body
    );
    this.returnTypes.set(expression, functionType.returnType);

    return functionType;
  }

  private inferIfExpression(expression: IfExpression): RayType {
    this.validateBooleanCondition(expression.condition);
    const thenType = this.validateExpression(expression.thenExpression);
    const elseType = this.validateExpression(expression.elseExpression);

    if (thenType.equals(elseType)) {
      return thenType;
    }

    return typeRelations.unionOf([thenType, elseType]);
  }

  private inferParenthesizedExpression(
    expression: ParenthesizedExpression
  ): RayType {
    return this.validateExpression(expression.inner);
  }

  private resolveTypeNode(node: TypeNode): RayType {
    switch (node.kind) {
      case 'NamedType':
        return this.resolveNamedType(node.name, node.span);
      case 'ArrayType':
        return new ArrayType(this.resolveTypeNode(node.element));
      case 'TableType': {
        const fields = new Map<string, RayType>();

        for (const field of node.fields) {
          fields.set(field.name, this.resolveTypeNode(field.type));
        }

        return new RecordType(fields);
      }
      case 'FunctionType':
        return new FunctionType(
          node.parameters.map((parameter) =>
            this.resolveTypeNode(parameter.type)
          ),
          this.resolveTypeNode(node.returnType)
        );
      case 'UnionType':
        return typeRelations.unionOf(
          node.members.map((member) => this.resolveTypeNode(member))
        );
      case 'OptionalType':
        return typeRelations.unionOf([
          this.resolveTypeNode(node.inner),
          nullType,
        ]);
      case 'LiteralType':
        if (typeof node.value === 'boolean') {
          return booleanType;
        }

        return typeof node.value === 'number' ? numberType : stringType;
    }
  }

  private resolveNamedType(name: string, span: SourceSpan): RayType {
    const alias = this.typeAliases.get(name);

    if (alias !== undefined) {
      if (this.resolvingAliases.has(name)) {
        this.report(`Type alias '${name}' refers to itself.`, span);
        return unknownType;
      }

      this.resolvingAliases.add(name);
      const resolved = this.resolveTypeNode(alias);
      this.resolvingAliases.delete(name);

      return resolved;
    }

    switch (name) {
      case 'number':
        return numberType;
      case 'string':
        return stringType;
      case 'boolean':
        return booleanType;
      case 'null':
        return nullType;
      default:
        this.report(`Unknown type '${name}'.`, span);
        return unknownType;
    }
  }

  private checkAssignable(
    source: RayType,
    target: RayType,
    span: SourceSpan,
    description: string
  ): void {
    if (!typeRelations.isAssignable(source, target)) {
      this.report(
        `Cannot assign ${source.toString()} to ${description} of type ${target.toString()}.`,
        span
      );
    }
  }

  private expectNumber(
    type: RayType,
    span: SourceSpan,
    description: string
  ): void {
    if (!(type instanceof UnknownType) && !type.equals(numberType)) {
      this.report(
        `Expected a number for ${description}, found ${type.toString()}.`,
        span
      );
    }
  }

  private expectBoolean(
    type: RayType,
    span: SourceSpan,
    description: string
  ): void {
    if (!(type instanceof UnknownType) && !(type instanceof BooleanType)) {
      this.report(
        `Expected a boolean for ${description}, found ${type.toString()}.`,
        span
      );
    }
  }

  private expectConcatenable(type: RayType, span: SourceSpan): void {
    if (type instanceof UnknownType) {
      return;
    }

    if (type.equals(stringType) || type.equals(numberType)) {
      return;
    }

    this.report(`Cannot concatenate a value of type ${type.toString()}.`, span);
  }

  private describeSymbol(symbol: VariableSymbol): string {
    switch (symbol.kind) {
      case 'const':
        return 'constant';
      case 'parameter':
        return 'parameter';
      case 'loop':
        return 'loop variable';
      case 'builtin':
        return 'builtin';
      case 'let':
        return 'local';
    }
  }

  private collectExport(
    name: string,
    type: RayType,
    isExported: boolean
  ): void {
    if (!isExported) {
      return;
    }

    if (this.scopes.length !== 1) {
      this.report(
        'Exported declarations must be at the top level of a module.',
        builtinSpan
      );
      return;
    }

    this.exports.set(name, type);
  }

  private report(message: string, span: SourceSpan): void {
    this.diagnostics.error(message, span);
  }

  private pushScope(): void {
    this.scopes.push(new Map<string, VariableSymbol>());
  }

  private popScope(): void {
    this.scopes.pop();
  }

  private declare(symbol: VariableSymbol, span: SourceSpan): void {
    const scope = this.scopes[this.scopes.length - 1];

    if (scope === undefined) {
      throw new Error('Cannot declare a symbol without an active scope.');
    }

    if (scope.has(symbol.name)) {
      this.report(`Duplicate declaration of '${symbol.name}'.`, span);
    }

    scope.set(symbol.name, symbol);
  }

  private resolve(name: string): VariableSymbol | null {
    for (let index = this.scopes.length - 1; index >= 0; index -= 1) {
      const symbol = this.scopes[index]?.get(name);

      if (symbol !== undefined) {
        return symbol;
      }
    }

    return null;
  }
}
