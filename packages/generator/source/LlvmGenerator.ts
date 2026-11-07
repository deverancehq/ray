import type {
  FunctionDeclaration,
  ArrayExpression,
  AssignmentStatement,
  BinaryExpression,
  Block,
  CallExpression,
  ConstStatement,
  Expression,
  FunctionExpression,
  IfExpression,
  IfStatement,
  IndexExpression,
  InterpolatedStringExpression,
  LocalStatement,
  MemberExpression,
  NumericForStatement,
  RepeatStatement,
  ReturnStatement,
  Statement,
  TableExpression,
  UnaryExpression,
  WhileStatement,
} from '@ray/parser';
import {
  BooleanType,
  NullType,
  NumberType,
  RayType,
  RecordType,
  UnionType,
  ValidatorResult,
} from '@ray/validator';

import {
  collectBoundNames,
  collectFreeNames,
  collectNamesReferencedInNestedFunctions,
} from './analysis/AstTraversal.js';
import { IrFunction, IrModule } from './llvm/IrModule.js';

const nullTag = 0;
const booleanTag = 1;
const numberTag = 2;

const runtimeSignatures = [
  'void @ray_runtime_initialize()',
  'void @ray_runtime_shutdown()',
  '%RayValue @ray_number(double)',
  '%RayValue @ray_string(ptr, i64)',
  '%RayValue @ray_concatenate(%RayValue, %RayValue)',
  '%RayValue @ray_to_string(%RayValue)',
  'i64 @ray_values_equal(%RayValue, %RayValue)',
  'void @ray_print(%RayValue)',
  '%RayValue @ray_table_new()',
  '%RayValue @ray_table_get(%RayValue, %RayValue)',
  'void @ray_table_set(%RayValue, %RayValue, %RayValue)',
  '%RayValue @ray_array_new()',
  'void @ray_array_push(%RayValue, %RayValue)',
  '%RayValue @ray_array_get(%RayValue, i64)',
  'void @ray_array_set(%RayValue, i64, %RayValue)',
  'i64 @ray_value_length(%RayValue)',
  'ptr @ray_cell_new()',
  '%RayValue @ray_closure_new(ptr, i64)',
  'ptr @ray_closure_function(%RayValue)',
  'void @ray_closure_set_capture_pointer(%RayValue, i64, ptr)',
  'ptr @ray_closure_get_capture_pointer(%RayValue, i64)',
  'void @ray_root_register(ptr)',
  'void @ray_root_unregister(ptr)',
];

class VariableSlot {
  constructor(
    public readonly name: string,
    public readonly pointer: string,
    public readonly isCell: boolean
  ) {}
}

export class ModuleImportBinding {
  constructor(
    public readonly localName: string,
    public readonly moduleIdentifier: string,
    public readonly exportName: string
  ) {}
}

export class ModuleUnit {
  constructor(
    public readonly identifier: string,
    public readonly validated: ValidatorResult,
    public readonly imports: readonly ModuleImportBinding[] = [],
    public readonly isEntryPoint: boolean = false
  ) {}
}

class LoopLabels {
  constructor(
    public readonly breakLabel: string,
    public readonly continueLabel: string
  ) {}
}

export class LlvmGenerator {
  private readonly module = new IrModule();
  private expressionTypes: ReadonlyMap<Expression, RayType> = new Map();
  private declarationTypes: ValidatorResult['declarationTypes'] = new Map();
  private parameterTypes: ValidatorResult['parameterTypes'] = new Map();
  private returnTypes: ValidatorResult['returnTypes'] = new Map();
  private readonly scopes: Map<string, VariableSlot>[] = [];
  private readonly loops: LoopLabels[] = [];
  private capturedNames: ReadonlySet<string> = new Set<string>();
  private function = new IrFunction('placeholder', null, []);
  private returnSlot = '';
  private registeredRoots: string[] = [];
  private returnLabel = '';
  private functionCounter = 0;

  constructor(private readonly units: readonly ModuleUnit[]) {
    this.declareRuntimeFunctions();
  }

  public generate(): string {
    for (const unit of this.units) {
      this.emitUnit(unit);
    }

    this.emitEntryPoint();

    return this.module.render();
  }

  private emitUnit(unit: ModuleUnit): void {
    this.expressionTypes = unit.validated.expressionTypes;
    this.declarationTypes = unit.validated.declarationTypes;
    this.parameterTypes = unit.validated.parameterTypes;
    this.returnTypes = unit.validated.returnTypes;
    this.module.addGlobal(
      `@ray.module.${unit.identifier}.state = internal global i8 0, align 1`
    );
    this.module.addGlobal(
      `@ray.module.${unit.identifier}.value = internal global %RayValue zeroinitializer, align 8`
    );

    this.emitFunction(
      `ray_module_${unit.identifier}_body`,
      [],
      unit.validated.program.body,
      [],
      false,
      unit.imports,
      [...unit.validated.exports.keys()]
    );

    const wrapper = new IrFunction(
      `ray_module_${unit.identifier}`,
      '%RayValue',
      []
    );
    wrapper.emit(
      `%loaded = load i8, ptr @ray.module.${unit.identifier}.state, align 1`
    );
    wrapper.emit('%ready = icmp ne i8 %loaded, 0');
    wrapper.conditionalBranch('%ready', 'cached', 'load');
    wrapper.beginBlock('cached');
    wrapper.emit(
      `%cachedValue = load %RayValue, ptr @ray.module.${unit.identifier}.value, align 8`
    );
    wrapper.returnValue('%cachedValue');
    wrapper.beginBlock('load');
    wrapper.emit(
      `%loadedValue = call %RayValue @ray_module_${unit.identifier}_body()`
    );
    wrapper.emit(
      `store %RayValue %loadedValue, ptr @ray.module.${unit.identifier}.value, align 8`
    );
    wrapper.emit(
      `store i8 1, ptr @ray.module.${unit.identifier}.state, align 1`
    );
    wrapper.returnValue('%loadedValue');
    this.module.addFunction(wrapper);
  }

  private declareRuntimeFunctions(): void {
    runtimeSignatures.forEach((signature) => this.module.declare(signature));
  }

  private emitEntryPoint(): void {
    const entryPoint = new IrFunction('main', 'i32', []);
    entryPoint.emit('call void @ray_runtime_initialize()');

    for (const unit of this.units) {
      entryPoint.emit(
        `call void @ray_root_register(ptr @ray.module.${unit.identifier}.value)`
      );
    }

    const entryUnit =
      this.units.find((unit) => unit.isEntryPoint) ?? this.units[0];

    if (entryUnit !== undefined) {
      entryPoint.emit(
        `%programResult = call %RayValue @ray_module_${entryUnit.identifier}()`
      );
    }

    entryPoint.emit('call void @ray_runtime_shutdown()');
    entryPoint.emit('ret i32 0');
    this.module.addFunction(entryPoint);
  }

  private emitFunction(
    name: string,
    parameterNames: readonly string[],
    body: Block,
    captures: readonly string[],
    isClosure: boolean,
    imports: readonly ModuleImportBinding[] = [],
    exportNames: readonly string[] = [],
    parameterTypes: readonly RayType[] = [],
    returnType?: RayType
  ): void {
    const parameters = isClosure
      ? [
          '%RayValue %closure',
          ...parameterNames.map(
            (_parameter, index) => `%RayValue %argument${index}`
          ),
        ]
      : parameterNames.map(
          (_parameter, index) => `%RayValue %argument${index}`
        );
    const previousFunction = this.function;
    const previousReturnSlot = this.returnSlot;
    const previousReturnLabel = this.returnLabel;
    const previousRoots = this.registeredRoots;
    const previousScopes = this.scopes.splice(0, this.scopes.length);
    const previousLoops = this.loops.splice(0, this.loops.length);
    const previousCaptured = this.capturedNames;

    const fn = new IrFunction(name, '%RayValue', parameters);
    this.function = fn;
    this.returnSlot = fn.prologueValue('returnSlot');
    this.returnLabel = fn.label('function_return');
    fn.emitPrologue(`${this.returnSlot} = alloca %RayValue, align 8`);
    fn.emitPrologue(
      `store %RayValue zeroinitializer, ptr ${this.returnSlot}, align 8`
    );
    this.registeredRoots = [];

    if (returnType === undefined || this.holdsReference(returnType)) {
      fn.emitPrologue(`call void @ray_root_register(ptr ${this.returnSlot})`);
      this.registeredRoots.push(this.returnSlot);
    }

    const referencedInNestedFunctions =
      collectNamesReferencedInNestedFunctions(body);
    const bound = collectBoundNames(body);
    this.capturedNames = new Set(
      [...referencedInNestedFunctions].filter((candidate) =>
        bound.has(candidate)
      )
    );

    this.scopes.push(new Map<string, VariableSlot>());

    if (isClosure) {
      captures.forEach((captureName, index) => {
        const pointer = fn.prologueValue('capture');
        fn.emitPrologue(
          `${pointer} = call ptr @ray_closure_get_capture_pointer(%RayValue %closure, i64 ${index})`
        );
        this.declareCell(captureName, pointer);
      });
    }

    parameterNames.forEach((parameterName, index) => {
      const slot = this.declareVariable(
        parameterName,
        parameterTypes[index] ?? undefined
      );
      this.storeVariable(slot, `%argument${index}`);
    });

    this.bindImports(imports);
    this.emitBlockInto(body);
    const storedExports = this.emitExports(exportNames);
    this.emitFunctionExit(!storedExports);

    this.function = previousFunction;
    this.registeredRoots = previousRoots;
    this.returnSlot = previousReturnSlot;
    this.returnLabel = previousReturnLabel;
    this.capturedNames = previousCaptured;
    this.scopes.length = 0;
    this.scopes.push(...previousScopes);
    this.loops.length = 0;
    this.loops.push(...previousLoops);
    this.module.addFunction(fn);
  }

  private bindImports(imports: readonly ModuleImportBinding[]): void {
    for (const binding of imports) {
      const moduleValue = this.function.value();
      this.function.emit(
        `${moduleValue} = call %RayValue @ray_module_${binding.moduleIdentifier}()`
      );
      const key = this.emitString(binding.exportName);
      const imported = this.function.value();
      this.function.emit(
        `${imported} = call %RayValue @ray_table_get(%RayValue ${moduleValue}, %RayValue ${key})`
      );
      this.storeVariable(this.declareVariable(binding.localName), imported);
    }
  }

  private emitExports(exportNames: readonly string[]): boolean {
    if (exportNames.length === 0 || this.function.terminated) {
      return false;
    }

    const table = this.function.value();
    this.function.emit(`${table} = call %RayValue @ray_table_new()`);

    for (const name of exportNames) {
      const slot = this.resolveVariable(name);

      if (slot === null) {
        continue;
      }

      const value = this.loadVariable(slot);
      const key = this.emitString(name);
      this.function.emit(
        `call void @ray_table_set(%RayValue ${table}, %RayValue ${key}, %RayValue ${value})`
      );
    }

    this.function.emit(
      `store %RayValue ${table}, ptr ${this.returnSlot}, align 8`
    );

    return true;
  }

  private emitFunctionExit(storeDefaultValue = true): void {
    const fn = this.function;

    if (!fn.terminated) {
      if (storeDefaultValue) {
        const value = this.emitNull();
        fn.emit(`store %RayValue ${value}, ptr ${this.returnSlot}, align 8`);
      }

      fn.branch(this.returnLabel);
    }

    fn.beginBlock(this.returnLabel);

    for (const root of this.registeredRoots) {
      fn.emit(`call void @ray_root_unregister(ptr ${root})`);
    }

    const result = fn.value();
    fn.emit(`${result} = load %RayValue, ptr ${this.returnSlot}, align 8`);
    fn.returnValue(result);
  }

  private emitBlockInto(block: Block): void {
    for (const statement of block.statements) {
      if (this.function.terminated) {
        return;
      }

      this.emitStatement(statement);
    }
  }

  private emitStatement(statement: Statement): void {
    switch (statement.kind) {
      case 'LocalStatement':
        this.emitLocalStatement(statement);
        return;
      case 'ConstStatement':
        this.emitConstStatement(statement);
        return;
      case 'AssignmentStatement':
        this.emitAssignmentStatement(statement);
        return;
      case 'ExpressionStatement':
        this.emitExpression(statement.expression);
        return;
      case 'IfStatement':
        this.emitIfStatement(statement);
        return;
      case 'WhileStatement':
        this.emitWhileStatement(statement);
        return;
      case 'RepeatStatement':
        this.emitRepeatStatement(statement);
        return;
      case 'NumericForStatement':
        this.emitNumericForStatement(statement);
        return;
      case 'DoStatement':
        this.pushScope();
        this.emitBlockInto(statement.body);
        this.popScope();
        return;
      case 'TypeAliasStatement':
        return;
      case 'FunctionDeclaration':
        this.emitFunctionDeclaration(statement);
        return;
      case 'ReturnStatement':
        this.emitReturnStatement(statement);
        return;
      case 'BreakStatement':
        this.emitBreakStatement();
        return;
      case 'ContinueStatement':
        this.emitContinueStatement();
        return;
    }
  }

  private emitLocalStatement(statement: LocalStatement): void {
    const value =
      statement.initializer === null
        ? this.emitNull()
        : this.emitExpression(statement.initializer);
    const slot = this.declareVariable(
      statement.name,
      this.declarationTypes.get(statement)
    );
    this.storeVariable(slot, value);
  }

  private emitConstStatement(statement: ConstStatement): void {
    const value = this.emitExpression(statement.initializer);
    const slot = this.declareVariable(
      statement.name,
      this.declarationTypes.get(statement)
    );
    this.storeVariable(slot, value);
  }

  private emitAssignmentStatement(statement: AssignmentStatement): void {
    if (statement.target.kind === 'IdentifierExpression') {
      const value = this.emitExpression(statement.value);
      const slot = this.resolveVariable(statement.target.name);

      if (slot === null) {
        return;
      }

      this.storeVariable(slot, value);
      return;
    }

    if (statement.target.kind === 'MemberExpression') {
      const target = statement.target;
      const table = this.emitExpression(target.target);
      const value = this.emitExpression(statement.value);
      const key = this.emitString(target.name);
      this.function.emit(
        `call void @ray_table_set(%RayValue ${table}, %RayValue ${key}, %RayValue ${value})`
      );
      return;
    }

    if (statement.target.kind === 'IndexExpression') {
      const target = statement.target;
      const array = this.emitExpression(target.target);
      const index = this.emitIndex(target.index);
      const value = this.emitExpression(statement.value);
      this.function.emit(
        `call void @ray_array_set(%RayValue ${array}, i64 ${index}, %RayValue ${value})`
      );
      return;
    }

    this.emitExpression(statement.value);
  }

  private emitIfStatement(statement: IfStatement): void {
    const endLabel = this.function.label('if_end');
    const clauses = statement.clauses;

    clauses.forEach((clause, index) => {
      const thenLabel = this.function.label('if_then');
      const isLast =
        index === clauses.length - 1 && statement.elseBody === null;
      const nextLabel = isLast ? endLabel : this.function.label('if_next');
      const condition = this.toCondition(this.emitExpression(clause.condition));
      this.function.conditionalBranch(condition, thenLabel, nextLabel);
      this.function.beginBlock(thenLabel);
      this.pushScope();
      this.emitBlockInto(clause.body);
      this.popScope();

      if (!this.function.terminated) {
        this.function.branch(endLabel);
      }

      this.function.beginBlock(nextLabel);
    });

    if (statement.elseBody !== null) {
      this.pushScope();
      this.emitBlockInto(statement.elseBody);
      this.popScope();

      if (!this.function.terminated) {
        this.function.branch(endLabel);
      }
    }

    this.function.beginBlock(endLabel);
  }

  private emitWhileStatement(statement: WhileStatement): void {
    const conditionLabel = this.function.label('while_condition');
    const bodyLabel = this.function.label('while_body');
    const endLabel = this.function.label('while_end');

    this.function.branch(conditionLabel);
    this.function.beginBlock(conditionLabel);
    const condition = this.toCondition(
      this.emitExpression(statement.condition)
    );
    this.function.conditionalBranch(condition, bodyLabel, endLabel);

    this.function.beginBlock(bodyLabel);
    this.loops.push(new LoopLabels(endLabel, conditionLabel));
    this.pushScope();
    this.emitBlockInto(statement.body);
    this.popScope();
    this.loops.pop();

    if (!this.function.terminated) {
      this.function.branch(conditionLabel);
    }

    this.function.beginBlock(endLabel);
  }

  private emitRepeatStatement(statement: RepeatStatement): void {
    const bodyLabel = this.function.label('repeat_body');
    const conditionLabel = this.function.label('repeat_condition');
    const endLabel = this.function.label('repeat_end');

    this.function.branch(bodyLabel);
    this.function.beginBlock(bodyLabel);
    this.loops.push(new LoopLabels(endLabel, conditionLabel));
    this.pushScope();
    this.emitBlockInto(statement.body);
    this.popScope();
    this.loops.pop();

    if (!this.function.terminated) {
      this.function.branch(conditionLabel);
    }

    this.function.beginBlock(conditionLabel);
    const condition = this.toCondition(
      this.emitExpression(statement.condition)
    );
    this.function.conditionalBranch(condition, endLabel, bodyLabel);
    this.function.beginBlock(endLabel);
  }

  private emitNumericForStatement(statement: NumericForStatement): void {
    const startValue = this.toDouble(this.emitExpression(statement.start));
    const limitValue = this.toDouble(this.emitExpression(statement.end));
    const stepValue =
      statement.step === null
        ? formatDouble(1)
        : this.toDouble(this.emitExpression(statement.step));
    const indexSlot = this.declareVariable(
      statement.name,
      this.declarationTypes.get(statement)
    );

    const headLabel = this.function.label('for_condition');
    const bodyLabel = this.function.label('for_body');
    const incrementLabel = this.function.label('for_increment');
    const endLabel = this.function.label('for_end');

    const counterPointer = indexSlot.isCell
      ? this.declareNumberSlot()
      : indexSlot.pointer;

    this.storeNumber(counterPointer, startValue);
    this.function.branch(headLabel);

    this.function.beginBlock(headLabel);
    const current = this.loadNumber(counterPointer);
    const positive = this.function.value();
    this.function.emit(
      `${positive} = fcmp oge double ${stepValue}, 0.000000e+00`
    );
    const rising = this.function.value();
    this.function.emit(`${rising} = fcmp ole double ${current}, ${limitValue}`);
    const falling = this.function.value();
    this.function.emit(
      `${falling} = fcmp oge double ${current}, ${limitValue}`
    );
    const condition = this.function.value();
    this.function.emit(
      `${condition} = select i1 ${positive}, i1 ${rising}, i1 ${falling}`
    );
    this.function.conditionalBranch(condition, bodyLabel, endLabel);

    this.function.beginBlock(bodyLabel);

    if (indexSlot.isCell) {
      this.rebindCell(indexSlot, counterPointer);
    }

    this.loops.push(new LoopLabels(endLabel, incrementLabel));
    this.pushScope();
    this.emitBlockInto(statement.body);
    this.popScope();
    this.loops.pop();

    if (!this.function.terminated) {
      this.function.branch(incrementLabel);
    }

    this.function.beginBlock(incrementLabel);
    const updated = this.loadNumber(counterPointer);
    const incremented = this.function.value();
    this.function.emit(`${incremented} = fadd double ${updated}, ${stepValue}`);
    this.storeNumber(counterPointer, incremented);
    this.function.branch(headLabel);
    this.function.beginBlock(endLabel);
  }

  private emitFunctionDeclaration(statement: FunctionDeclaration): void {
    const parameterNames = statement.parameters.map(
      (parameter) => parameter.name
    );
    const functionName = `ray_function_${statement.name}_${this.functionCounter}`;
    this.functionCounter += 1;

    const slot =
      this.resolveVariable(statement.name) ??
      this.declareVariable(statement.name);
    const captures = collectFreeNames(statement.body).filter(
      (name) => this.resolveVariable(name) !== null
    );
    const closure = this.createClosure(functionName, captures);
    this.storeVariable(slot, closure);

    this.emitFunction(
      functionName,
      parameterNames,
      statement.body,
      captures,
      true,
      [],
      [],
      this.parameterTypes.get(statement) ?? [],
      this.returnTypes.get(statement)
    );
  }

  private emitReturnStatement(statement: ReturnStatement): void {
    const value =
      statement.value === null
        ? this.emitNull()
        : this.emitExpression(statement.value);
    this.function.emit(
      `store %RayValue ${value}, ptr ${this.returnSlot}, align 8`
    );
    this.function.branch(this.returnLabel);
  }

  private emitBreakStatement(): void {
    const loop = this.loops[this.loops.length - 1];

    if (loop !== undefined) {
      this.function.branch(loop.breakLabel);
    }
  }

  private emitContinueStatement(): void {
    const loop = this.loops[this.loops.length - 1];

    if (loop !== undefined) {
      this.function.branch(loop.continueLabel);
    }
  }

  private emitExpression(expression: Expression): string {
    switch (expression.kind) {
      case 'NumberLiteral':
        return this.emitNumber(expression.value);
      case 'StringLiteral':
        return this.emitString(expression.value);
      case 'BooleanLiteral':
        return this.emitBoolean(expression.value);
      case 'NullLiteral':
        return this.emitNull();
      case 'IdentifierExpression': {
        const slot = this.resolveVariable(expression.name);

        if (slot === null) {
          return this.emitNull();
        }

        return this.loadVariable(slot);
      }
      case 'ParenthesizedExpression':
        return this.emitExpression(expression.inner);
      case 'BinaryExpression':
        return this.emitBinaryExpression(expression);
      case 'UnaryExpression':
        return this.emitUnaryExpression(expression);
      case 'CallExpression':
        return this.emitCallExpression(expression);
      case 'MemberExpression':
        return this.emitMemberExpression(expression);
      case 'IndexExpression':
        return this.emitIndexExpression(expression);
      case 'InterpolatedStringExpression':
        return this.emitInterpolatedString(expression);
      case 'TableExpression':
        return this.emitTableExpression(expression);
      case 'ArrayExpression':
        return this.emitArrayExpression(expression);
      case 'FunctionExpression':
        return this.emitFunctionExpression(expression);
      case 'IfExpression':
        return this.emitIfExpression(expression);
    }
  }

  private emitBinaryExpression(expression: BinaryExpression): string {
    if (expression.operator === 'Concatenate') {
      const left = this.emitExpression(expression.left);
      const right = this.emitExpression(expression.right);
      const result = this.function.value();
      this.function.emit(
        `${result} = call %RayValue @ray_concatenate(%RayValue ${left}, %RayValue ${right})`
      );
      return result;
    }

    if (expression.operator === 'And' || expression.operator === 'Or') {
      const left = this.emitExpression(expression.left);
      const right = this.emitExpression(expression.right);
      const leftValue = this.function.value();
      this.function.emit(`${leftValue} = extractvalue %RayValue ${left}, 1`);
      const rightValue = this.function.value();
      this.function.emit(`${rightValue} = extractvalue %RayValue ${right}, 1`);
      const result = this.function.value();
      const instruction = expression.operator === 'And' ? 'and' : 'or';
      this.function.emit(
        `${result} = ${instruction} i64 ${leftValue}, ${rightValue}`
      );
      return this.emitRayValue(booleanTag, result);
    }

    if (
      expression.operator === 'Equals' ||
      expression.operator === 'NotEquals'
    ) {
      const left = this.emitExpression(expression.left);
      const right = this.emitExpression(expression.right);
      const compared = this.function.value();
      this.function.emit(
        `${compared} = call i64 @ray_values_equal(%RayValue ${left}, %RayValue ${right})`
      );
      const flag = this.function.value();

      if (expression.operator === 'Equals') {
        this.function.emit(`${flag} = icmp ne i64 ${compared}, 0`);
      } else {
        this.function.emit(`${flag} = icmp eq i64 ${compared}, 0`);
      }

      return this.fromCondition(flag);
    }

    if (
      expression.operator === 'LessThan' ||
      expression.operator === 'LessThanEquals' ||
      expression.operator === 'GreaterThan' ||
      expression.operator === 'GreaterThanEquals'
    ) {
      const left = this.toDouble(this.emitExpression(expression.left));
      const right = this.toDouble(this.emitExpression(expression.right));
      const instruction =
        expression.operator === 'LessThan'
          ? 'olt'
          : expression.operator === 'LessThanEquals'
            ? 'ole'
            : expression.operator === 'GreaterThan'
              ? 'ogt'
              : 'oge';
      const flag = this.function.value();
      this.function.emit(
        `${flag} = fcmp ${instruction} double ${left}, ${right}`
      );
      return this.fromCondition(flag);
    }

    const left = this.toDouble(this.emitExpression(expression.left));
    const right = this.toDouble(this.emitExpression(expression.right));

    switch (expression.operator) {
      case 'Add':
      case 'Subtract':
      case 'Multiply':
      case 'Divide': {
        const result = this.function.value();
        this.function.emit(
          `${result} = ${this.arithmeticInstruction(expression.operator)} double ${left}, ${right}`
        );
        return this.fromDouble(result);
      }
      case 'Modulo': {
        const remainder = this.function.value();
        this.function.emit(`${remainder} = frem double ${left}, ${right}`);
        return this.fromDouble(remainder);
      }
      case 'FloorDivide':
        return this.emitFloorDivide(left, right);
      case 'Power':
        return this.emitPower(left, right);
      default:
        return this.emitNull();
    }
  }

  private arithmeticInstruction(
    operator: BinaryExpression['operator']
  ): string {
    switch (operator) {
      case 'Add':
        return 'fadd';
      case 'Subtract':
        return 'fsub';
      case 'Multiply':
        return 'fmul';
      default:
        return 'fdiv';
    }
  }

  private emitFloorDivide(left: string, right: string): string {
    const quotient = this.function.value();
    this.function.emit(`${quotient} = fdiv double ${left}, ${right}`);
    const floored = this.function.value();
    this.function.emit(
      `${floored} = call double @llvm.floor.f64(double ${quotient})`
    );
    this.module.declare('double @llvm.floor.f64(double)');
    return this.fromDouble(floored);
  }

  private emitPower(left: string, right: string): string {
    this.module.declare('double @llvm.pow.f64(double, double)');
    const result = this.function.value();
    this.function.emit(
      `${result} = call double @llvm.pow.f64(double ${left}, double ${right})`
    );
    return this.fromDouble(result);
  }

  private emitUnaryExpression(expression: UnaryExpression): string {
    if (expression.operator === 'Negate') {
      const operand = this.toDouble(this.emitExpression(expression.operand));
      const negated = this.function.value();
      this.function.emit(`${negated} = fneg double ${operand}`);
      return this.fromDouble(negated);
    }

    if (expression.operator === 'Not') {
      const operand = this.emitExpression(expression.operand);
      const payload = this.function.value();
      this.function.emit(`${payload} = extractvalue %RayValue ${operand}, 1`);
      const flipped = this.function.value();
      this.function.emit(`${flipped} = xor i64 ${payload}, 1`);
      return this.emitRayValue(booleanTag, flipped);
    }

    const operand = this.emitExpression(expression.operand);
    const length = this.function.value();
    this.function.emit(
      `${length} = call i64 @ray_value_length(%RayValue ${operand})`
    );
    const asDouble = this.function.value();
    this.function.emit(`${asDouble} = sitofp i64 ${length} to double`);
    return this.fromDouble(asDouble);
  }

  private emitCallExpression(expression: CallExpression): string {
    const argumentsList: string[] = [];
    let callee: string;

    if (expression.methodName !== null) {
      const receiver = this.emitExpression(expression.callee);
      callee = this.emitTableGet(receiver, expression.methodName);
      argumentsList.push(receiver);
      expression.argumentsList.forEach((argument) => {
        argumentsList.push(this.emitExpression(argument));
      });
    } else if (
      expression.callee.kind === 'IdentifierExpression' &&
      this.resolveVariable(expression.callee.name) === null &&
      this.isBuiltin(expression.callee.name)
    ) {
      return this.emitBuiltinCall(expression.callee.name, expression);
    } else {
      callee = this.emitExpression(expression.callee);
      expression.argumentsList.forEach((argument) => {
        argumentsList.push(this.emitExpression(argument));
      });
    }

    const functionPointer = this.function.value();
    this.function.emit(
      `${functionPointer} = call ptr @ray_closure_function(%RayValue ${callee})`
    );
    const callArguments = [
      `%RayValue ${callee}`,
      ...argumentsList.map((argument) => `%RayValue ${argument}`),
    ];
    const result = this.function.value();
    this.function.emit(
      `${result} = call %RayValue ${functionPointer}(${callArguments.join(', ')})`
    );

    return result;
  }

  private emitBuiltinCall(name: string, expression: CallExpression): string {
    const firstArgument = expression.argumentsList[0];
    const argument =
      firstArgument === undefined
        ? this.emitNull()
        : this.emitExpression(firstArgument);

    for (let index = 1; index < expression.argumentsList.length; index += 1) {
      const extra = expression.argumentsList[index];

      if (extra !== undefined) {
        this.emitExpression(extra);
      }
    }

    if (name === 'tostring') {
      const converted = this.function.value();
      this.function.emit(
        `${converted} = call %RayValue @ray_to_string(%RayValue ${argument})`
      );
      return converted;
    }

    this.function.emit(`call void @ray_print(%RayValue ${argument})`);
    return this.emitNull();
  }

  private emitMemberExpression(expression: MemberExpression): string {
    const target = this.emitExpression(expression.target);
    return this.emitTableGet(target, expression.name);
  }

  private emitIndexExpression(expression: IndexExpression): string {
    const targetType = this.expressionTypes.get(expression.target);
    const target = this.emitExpression(expression.target);

    if (
      targetType instanceof RecordType &&
      expression.index.kind === 'StringLiteral'
    ) {
      return this.emitTableGet(target, expression.index.value);
    }

    const index = this.emitIndex(expression.index);
    const result = this.function.value();
    this.function.emit(
      `${result} = call %RayValue @ray_array_get(%RayValue ${target}, i64 ${index})`
    );
    return result;
  }

  private emitTableGet(table: string, fieldName: string): string {
    const key = this.emitString(fieldName);
    const result = this.function.value();
    this.function.emit(
      `${result} = call %RayValue @ray_table_get(%RayValue ${table}, %RayValue ${key})`
    );
    return result;
  }

  private emitInterpolatedString(
    expression: InterpolatedStringExpression
  ): string {
    let result: string | null = null;

    for (const part of expression.parts) {
      if (typeof part === 'string') {
        if (part === '' && result !== null) {
          continue;
        }

        result = this.appendString(result, this.emitString(part));
        continue;
      }

      result = this.appendString(
        result,
        this.convertToString(this.emitExpression(part), part)
      );
    }

    return result ?? this.emitString('');
  }

  private appendString(current: string | null, value: string): string {
    if (current === null) {
      return value;
    }

    const result = this.function.value();
    this.function.emit(
      `${result} = call %RayValue @ray_concatenate(%RayValue ${current}, %RayValue ${value})`
    );

    return result;
  }

  private convertToString(value: string, expression: Expression): string {
    const type = this.expressionTypes.get(expression);

    if (type instanceof NumberType) {
      const converted = this.function.value();
      this.function.emit(
        `${converted} = call %RayValue @ray_to_string(%RayValue ${value})`
      );
      return converted;
    }

    return value;
  }

  private emitTableExpression(expression: TableExpression): string {
    const table = this.function.value();
    this.function.emit(`${table} = call %RayValue @ray_table_new()`);

    for (const field of expression.fields) {
      const value = this.emitExpression(field.value);
      const key = this.emitString(field.name);
      this.function.emit(
        `call void @ray_table_set(%RayValue ${table}, %RayValue ${key}, %RayValue ${value})`
      );
    }

    return table;
  }

  private emitArrayExpression(expression: ArrayExpression): string {
    const array = this.function.value();
    this.function.emit(`${array} = call %RayValue @ray_array_new()`);

    for (const element of expression.elements) {
      const value = this.emitExpression(element);
      this.function.emit(
        `call void @ray_array_push(%RayValue ${array}, %RayValue ${value})`
      );
    }

    return array;
  }

  private emitFunctionExpression(expression: FunctionExpression): string {
    const parameterNames = expression.parameters.map(
      (parameter) => parameter.name
    );
    const captures = collectFreeNames(expression.body).filter(
      (name) => this.resolveVariable(name) !== null
    );
    const functionName = `ray_function_${this.functionCounter}`;
    this.functionCounter += 1;
    const closure = this.createClosure(functionName, captures);
    this.emitFunction(
      functionName,
      parameterNames,
      expression.body,
      captures,
      true,
      [],
      [],
      this.parameterTypes.get(expression) ?? [],
      this.returnTypes.get(expression)
    );

    return closure;
  }

  private createClosure(
    functionName: string,
    captures: readonly string[]
  ): string {
    const closure = this.function.value();
    this.function.emit(
      `${closure} = call %RayValue @ray_closure_new(ptr @${functionName}, i64 ${captures.length})`
    );

    captures.forEach((captureName, index) => {
      const slot = this.resolveVariable(captureName);

      if (slot === null || !slot.isCell) {
        return;
      }

      const packed = this.function.value();
      this.function.emit(
        `${packed} = load %RayValue, ptr ${slot.pointer}, align 8`
      );
      const pointerBits = this.function.value();
      this.function.emit(
        `${pointerBits} = extractvalue %RayValue ${packed}, 1`
      );
      const pointer = this.function.value();
      this.function.emit(`${pointer} = inttoptr i64 ${pointerBits} to ptr`);
      this.function.emit(
        `call void @ray_closure_set_capture_pointer(%RayValue ${closure}, i64 ${index}, ptr ${pointer})`
      );
    });

    return closure;
  }

  private emitIfExpression(expression: IfExpression): string {
    const thenLabel = this.function.label('if_expression_then');
    const elseLabel = this.function.label('if_expression_else');
    const endLabel = this.function.label('if_expression_end');
    const condition = this.toCondition(
      this.emitExpression(expression.condition)
    );
    this.function.conditionalBranch(condition, thenLabel, elseLabel);

    this.function.beginBlock(thenLabel);
    const thenValue = this.emitExpression(expression.thenExpression);
    const thenBlock = this.function.currentLabel;
    this.function.branch(endLabel);

    this.function.beginBlock(elseLabel);
    const elseValue = this.emitExpression(expression.elseExpression);
    const elseBlock = this.function.currentLabel;
    this.function.branch(endLabel);

    this.function.beginBlock(endLabel);
    const result = this.function.value();
    this.function.emit(
      `${result} = phi %RayValue [ ${thenValue}, %${thenBlock} ], [ ${elseValue}, %${elseBlock} ]`
    );

    return result;
  }

  private emitIndex(expression: Expression): string {
    const value = this.toDouble(this.emitExpression(expression));
    const index = this.function.value();
    this.function.emit(`${index} = fptosi double ${value} to i64`);
    return index;
  }

  private emitRayValue(tag: number, payload: string): string {
    const withTag = this.function.value();
    this.function.emit(
      `${withTag} = insertvalue %RayValue undef, i64 ${tag}, 0`
    );
    const withPayload = this.function.value();
    this.function.emit(
      `${withPayload} = insertvalue %RayValue ${withTag}, i64 ${payload}, 1`
    );
    return withPayload;
  }

  private emitNumber(value: number): string {
    return this.emitRayValue(numberTag, floatBits(value));
  }

  private emitNull(): string {
    return this.emitRayValue(nullTag, '0');
  }

  private emitBoolean(value: boolean): string {
    return this.emitRayValue(booleanTag, value ? '1' : '0');
  }

  private emitString(value: string): string {
    const pointer = this.module.stringConstant(value);
    const length = Buffer.byteLength(value, 'utf8');
    const result = this.function.value();
    this.function.emit(
      `${result} = call %RayValue @ray_string(ptr ${pointer}, i64 ${length})`
    );
    return result;
  }

  private toDouble(value: string): string {
    const bits = this.function.value();
    this.function.emit(`${bits} = extractvalue %RayValue ${value}, 1`);
    const number = this.function.value();
    this.function.emit(`${number} = bitcast i64 ${bits} to double`);
    return number;
  }

  private fromDouble(value: string): string {
    const bits = this.function.value();
    this.function.emit(`${bits} = bitcast double ${value} to i64`);
    return this.emitRayValue(numberTag, bits);
  }

  private fromCondition(condition: string): string {
    const extended = this.function.value();
    this.function.emit(`${extended} = zext i1 ${condition} to i64`);
    return this.emitRayValue(booleanTag, extended);
  }

  private toCondition(value: string): string {
    const payload = this.function.value();
    this.function.emit(`${payload} = extractvalue %RayValue ${value}, 1`);
    const condition = this.function.value();
    this.function.emit(`${condition} = icmp ne i64 ${payload}, 0`);
    return condition;
  }

  private loadNumber(pointer: string): string {
    const packed = this.function.value();
    this.function.emit(`${packed} = load %RayValue, ptr ${pointer}, align 8`);
    const bits = this.function.value();
    this.function.emit(`${bits} = extractvalue %RayValue ${packed}, 1`);
    const number = this.function.value();
    this.function.emit(`${number} = bitcast i64 ${bits} to double`);
    return number;
  }

  private storeNumber(pointer: string, value: string): void {
    const bits = this.function.value();
    this.function.emit(`${bits} = bitcast double ${value} to i64`);
    const packed = this.function.value();
    this.function.emit(
      `${packed} = insertvalue %RayValue undef, i64 ${numberTag}, 0`
    );
    const finished = this.function.value();
    this.function.emit(
      `${finished} = insertvalue %RayValue ${packed}, i64 ${bits}, 1`
    );
    this.function.emit(`store %RayValue ${finished}, ptr ${pointer}, align 8`);
  }

  private loadVariable(slot: VariableSlot): string {
    if (!slot.isCell) {
      const value = this.function.value();
      this.function.emit(
        `${value} = load %RayValue, ptr ${slot.pointer}, align 8`
      );
      return value;
    }

    const packed = this.function.value();
    this.function.emit(
      `${packed} = load %RayValue, ptr ${slot.pointer}, align 8`
    );
    const pointerBits = this.function.value();
    this.function.emit(`${pointerBits} = extractvalue %RayValue ${packed}, 1`);
    const pointer = this.function.value();
    this.function.emit(`${pointer} = inttoptr i64 ${pointerBits} to ptr`);
    const value = this.function.value();
    this.function.emit(`${value} = load %RayValue, ptr ${pointer}, align 8`);
    return value;
  }

  private storeVariable(slot: VariableSlot, value: string): void {
    if (!slot.isCell) {
      this.function.emit(
        `store %RayValue ${value}, ptr ${slot.pointer}, align 8`
      );
      return;
    }

    const packed = this.function.value();
    this.function.emit(
      `${packed} = load %RayValue, ptr ${slot.pointer}, align 8`
    );
    const pointerBits = this.function.value();
    this.function.emit(`${pointerBits} = extractvalue %RayValue ${packed}, 1`);
    const pointer = this.function.value();
    this.function.emit(`${pointer} = inttoptr i64 ${pointerBits} to ptr`);
    this.function.emit(`store %RayValue ${value}, ptr ${pointer}, align 8`);
  }

  private declareVariable(name: string, type?: RayType): VariableSlot {
    if (this.capturedNames.has(name)) {
      return this.declareCell(name, null);
    }

    const pointer = this.function.prologueValue('slot');
    this.function.emitPrologue(`${pointer} = alloca %RayValue, align 8`);
    this.function.emitPrologue(
      `store %RayValue zeroinitializer, ptr ${pointer}, align 8`
    );

    if (type === undefined || this.holdsReference(type)) {
      this.function.emitPrologue(
        `call void @ray_root_register(ptr ${pointer})`
      );
      this.registeredRoots.push(pointer);
    }

    const slot = new VariableSlot(name, pointer, false);
    this.registerSlot(name, slot);
    return slot;
  }

  private holdsReference(type: RayType): boolean {
    if (
      type instanceof NumberType ||
      type instanceof BooleanType ||
      type instanceof NullType
    ) {
      return false;
    }

    if (type instanceof UnionType) {
      return type.members.some((member) => this.holdsReference(member));
    }

    return true;
  }

  private declareNumberSlot(): string {
    const pointer = this.function.prologueValue('counter');
    this.function.emitPrologue(`${pointer} = alloca %RayValue, align 8`);
    this.function.emitPrologue(
      `store %RayValue zeroinitializer, ptr ${pointer}, align 8`
    );

    return pointer;
  }

  private rebindCell(slot: VariableSlot, valuePointer: string): void {
    const cell = this.function.value();
    this.function.emit(`${cell} = call ptr @ray_cell_new()`);
    const value = this.function.value();
    this.function.emit(
      `${value} = load %RayValue, ptr ${valuePointer}, align 8`
    );
    this.function.emit(`store %RayValue ${value}, ptr ${cell}, align 8`);
    const bits = this.function.value();
    this.function.emit(`${bits} = ptrtoint ptr ${cell} to i64`);
    const packed = this.function.value();
    this.function.emit(
      `${packed} = insertvalue %RayValue zeroinitializer, i64 ${bits}, 1`
    );
    this.function.emit(
      `store %RayValue ${packed}, ptr ${slot.pointer}, align 8`
    );
  }

  private declareCell(name: string, existingCell: string | null): VariableSlot {
    const pointer = this.function.prologueValue('cellSlot');
    this.function.emitPrologue(`${pointer} = alloca %RayValue, align 8`);
    this.function.emitPrologue(
      `store %RayValue zeroinitializer, ptr ${pointer}, align 8`
    );
    this.function.emitPrologue(`call void @ray_root_register(ptr ${pointer})`);
    this.registeredRoots.push(pointer);
    const slot = new VariableSlot(name, pointer, true);
    this.registerSlot(name, slot);

    const cell = existingCell ?? this.function.value();

    if (existingCell === null) {
      this.function.emit(`${cell} = call ptr @ray_cell_new()`);
    }

    const bits = this.function.value();
    this.function.emit(`${bits} = ptrtoint ptr ${cell} to i64`);
    const finished = this.function.value();
    this.function.emit(
      `${finished} = insertvalue %RayValue zeroinitializer, i64 ${bits}, 1`
    );
    this.function.emit(`store %RayValue ${finished}, ptr ${pointer}, align 8`);

    return slot;
  }

  private registerSlot(name: string, slot: VariableSlot): void {
    const scope = this.scopes[this.scopes.length - 1];

    if (scope !== undefined) {
      scope.set(name, slot);
    }
  }

  private resolveVariable(name: string): VariableSlot | null {
    for (let index = this.scopes.length - 1; index >= 0; index -= 1) {
      const slot = this.scopes[index]?.get(name);

      if (slot !== undefined) {
        return slot;
      }
    }

    return null;
  }

  private pushScope(): void {
    this.scopes.push(new Map<string, VariableSlot>());
  }

  private popScope(): void {
    this.scopes.pop();
  }

  private isBuiltin(name: string): boolean {
    return name === 'print' || name === 'tostring';
  }
}

const floatBits = (value: number): string => {
  const view = new DataView(new ArrayBuffer(8));
  view.setFloat64(0, value);
  return view.getBigInt64(0).toString();
};

const formatDouble = (value: number): string => {
  const text = value.toPrecision(17);

  return text.includes('.') || text.includes('e') ? text : `${text}.000000e+00`;
};
