import {
  Diagnostic,
  DiagnosticBag,
  SourcePosition,
  SourceSpan,
  Token,
  TokenKind,
} from '@ray/syntax';

import { Block } from '../abstract-syntax-tree/Block.js';
import {
  ArrayExpression,
  BinaryExpression,
  BinaryOperator,
  CallExpression,
  Expression,
  FunctionExpression,
  FunctionParameter,
  IdentifierExpression,
  IfExpression,
  IndexExpression,
  InterpolatedStringExpression,
  MemberExpression,
  NullLiteral,
  NumberLiteral,
  ParenthesizedExpression,
  StringLiteral,
  TableExpression,
  TableField,
  UnaryExpression,
  BooleanLiteral,
} from '../abstract-syntax-tree/Expression.js';
import { Program } from '../abstract-syntax-tree/Program.js';
import {
  AssignmentStatement,
  BreakStatement,
  ConstStatement,
  ContinueStatement,
  DoStatement,
  ExpressionStatement,
  FunctionDeclaration,
  FunctionParameterDeclaration,
  IfClause,
  IfStatement,
  ImportBinding,
  ImportStatement,
  LocalStatement,
  NumericForStatement,
  RepeatStatement,
  ReturnStatement,
  Statement,
  TypeAliasStatement,
  WhileStatement,
} from '../abstract-syntax-tree/Statement.js';
import {
  ArrayType,
  FunctionType,
  FunctionTypeParameter,
  LiteralType,
  NamedType,
  OptionalType,
  TableType,
  TableTypeField,
  TypeNode,
  UnionType,
} from '../abstract-syntax-tree/TypeNode.js';
import { decodeInterpolatedText, stringValueOf } from './stringValue.js';

interface BinaryOperatorInfo {
  readonly operator: BinaryOperator;
  readonly precedence: number;
  readonly rightAssociative: boolean;
}

const binaryOperatorByToken = new Map<TokenKind, BinaryOperatorInfo>([
  ['OrKeyword', { operator: 'Or', precedence: 1, rightAssociative: false }],
  ['AndKeyword', { operator: 'And', precedence: 2, rightAssociative: false }],
  [
    'LessThan',
    { operator: 'LessThan', precedence: 3, rightAssociative: false },
  ],
  [
    'LessThanEquals',
    { operator: 'LessThanEquals', precedence: 3, rightAssociative: false },
  ],
  [
    'GreaterThan',
    { operator: 'GreaterThan', precedence: 3, rightAssociative: false },
  ],
  [
    'GreaterThanEquals',
    { operator: 'GreaterThanEquals', precedence: 3, rightAssociative: false },
  ],
  [
    'TildeEquals',
    { operator: 'NotEquals', precedence: 3, rightAssociative: false },
  ],
  [
    'DoubleEquals',
    { operator: 'Equals', precedence: 3, rightAssociative: false },
  ],
  [
    'DoubleDot',
    { operator: 'Concatenate', precedence: 4, rightAssociative: true },
  ],
  ['Plus', { operator: 'Add', precedence: 5, rightAssociative: false }],
  ['Minus', { operator: 'Subtract', precedence: 5, rightAssociative: false }],
  ['Star', { operator: 'Multiply', precedence: 6, rightAssociative: false }],
  ['Slash', { operator: 'Divide', precedence: 6, rightAssociative: false }],
  [
    'DoubleSlash',
    { operator: 'FloorDivide', precedence: 6, rightAssociative: false },
  ],
  ['Percent', { operator: 'Modulo', precedence: 6, rightAssociative: false }],
  ['Caret', { operator: 'Power', precedence: 8, rightAssociative: true }],
]);

const compoundAssignmentOperators = new Map<TokenKind, BinaryOperator>([
  ['PlusEquals', 'Add'],
  ['MinusEquals', 'Subtract'],
  ['StarEquals', 'Multiply'],
  ['SlashEquals', 'Divide'],
  ['DoubleSlashEquals', 'FloorDivide'],
  ['PercentEquals', 'Modulo'],
  ['CaretEquals', 'Power'],
  ['DoubleDotEquals', 'Concatenate'],
]);

const statementTerminators: readonly TokenKind[] = [
  TokenKind.EndOfFile,
  TokenKind.EndKeyword,
  TokenKind.ElseKeyword,
  TokenKind.ElseIfKeyword,
  TokenKind.UntilKeyword,
];

export class ParserResult {
  constructor(
    public readonly program: Program,
    public readonly diagnostics: readonly Diagnostic[]
  ) {}

  public get hasErrors(): boolean {
    return this.diagnostics.some(
      (diagnostic) => diagnostic.severity === 'error'
    );
  }
}

export class Parser {
  private readonly diagnostics = new DiagnosticBag();
  private tokenIndex = 0;

  constructor(private readonly tokens: readonly Token[]) {}

  public parseProgram(): ParserResult {
    const start = this.current().span.start;
    const body = this.parseBlock([]);
    const program = new Program(body, this.spanFrom(start));

    return new ParserResult(program, this.diagnostics.diagnostics);
  }

  private parseBlock(terminators: readonly TokenKind[]): Block {
    const start = this.current().span.start;
    const statements: Statement[] = [];

    while (!this.isBlockFinished(terminators)) {
      const indexBefore = this.tokenIndex;
      const statement = this.parseStatement();

      if (statement !== null) {
        statements.push(statement);
      }

      if (this.tokenIndex === indexBefore) {
        this.advance();
      }
    }

    return new Block(statements, this.spanFrom(start));
  }

  private isBlockFinished(terminators: readonly TokenKind[]): boolean {
    if (this.check(TokenKind.EndOfFile)) {
      return true;
    }

    if (statementTerminators.includes(this.current().kind)) {
      return true;
    }

    return terminators.includes(this.current().kind);
  }

  private parseStatement(): Statement | null {
    switch (this.current().kind) {
      case TokenKind.TypeKeyword:
        return this.parseTypeAliasStatement();
      case TokenKind.ImportKeyword:
        return this.parseImportStatement();
      case TokenKind.ExportKeyword:
        return this.parseExportedDeclaration();
      case TokenKind.LocalKeyword:
        return this.parseLocalStatement();
      case TokenKind.ConstKeyword:
        return this.parseConstStatement();
      case TokenKind.DoKeyword:
        return this.parseDoStatement();
      case TokenKind.WhileKeyword:
        return this.parseWhileStatement();
      case TokenKind.RepeatKeyword:
        return this.parseRepeatStatement();
      case TokenKind.IfKeyword:
        return this.parseIfStatement();
      case TokenKind.ForKeyword:
        return this.parseNumericForStatement();
      case TokenKind.FunctionKeyword:
        return this.parseFunctionDeclaration(false);
      case TokenKind.ReturnKeyword:
        return this.parseReturnStatement();
      case TokenKind.BreakKeyword:
        return this.parseBreakStatement();
      case TokenKind.ContinueKeyword:
        return this.parseContinueStatement();
      case TokenKind.Semicolon:
        this.advance();
        return null;
      default:
        return this.parseAssignmentOrExpressionStatement();
    }
  }

  private parseTypeAliasStatement(): Statement {
    const start = this.advance().span.start;
    const name = this.expect(
      TokenKind.Identifier,
      "Expected a type name after 'type'."
    ).lexeme;

    if (this.check(TokenKind.LessThan)) {
      this.report(
        'Generic type aliases are not supported yet.',
        this.current().span
      );
    }

    this.expect(TokenKind.Equals, "Expected '=' in a type alias.");
    const type = this.parseTypeNode();

    return new TypeAliasStatement(name, type, this.spanFrom(start));
  }

  private parseImportStatement(): Statement {
    const start = this.advance().span.start;
    const bindings: ImportBinding[] = [];
    this.expect(TokenKind.LeftBrace, "Expected '{' after 'import'.");

    while (
      !this.check(TokenKind.RightBrace) &&
      !this.check(TokenKind.EndOfFile)
    ) {
      const exportName = this.expect(
        TokenKind.Identifier,
        'Expected an imported name.'
      ).lexeme;
      let localName = exportName;

      if (this.checkContextualKeyword('as')) {
        this.advance();
        localName = this.expect(
          TokenKind.Identifier,
          'Expected a local name after ' as ''
        ).lexeme;
      }

      bindings.push(new ImportBinding(exportName, localName));

      if (!this.match(TokenKind.Comma)) {
        break;
      }
    }

    this.expect(TokenKind.RightBrace, "Expected '}' after the imported names.");
    this.expectContextualKeyword(
      'from',
      "Expected 'from' after the imported names."
    );
    const pathToken = this.expect(TokenKind.String, 'Expected a module path.');

    return new ImportStatement(
      bindings,
      stringValueOf(pathToken.lexeme),
      this.spanFrom(start)
    );
  }

  private parseExportedDeclaration(): Statement | null {
    this.advance();

    if (this.check(TokenKind.ConstKeyword)) {
      return this.parseConstStatement(true);
    }

    if (this.check(TokenKind.FunctionKeyword)) {
      return this.parseFunctionDeclaration(false, undefined, true);
    }

    this.report(
      "Only 'const' and 'function' declarations can be exported.",
      this.current().span
    );

    return null;
  }

  private parseLocalStatement(): Statement | null {
    const start = this.advance().span.start;

    if (this.check(TokenKind.FunctionKeyword)) {
      return this.parseFunctionDeclaration(true, start);
    }

    const name = this.expect(
      TokenKind.Identifier,
      "Expected a name after 'local'."
    ).lexeme;
    const typeAnnotation = this.parseOptionalTypeAnnotation();
    let initializer: Expression | null = null;

    if (this.match(TokenKind.Equals)) {
      initializer = this.parseExpression();
    }

    if (this.check(TokenKind.Comma)) {
      this.report(
        'Multiple local bindings are not supported yet.',
        this.current().span
      );
      this.skipToStatementEnd();
    }

    return new LocalStatement(
      name,
      typeAnnotation,
      initializer,
      this.spanFrom(start)
    );
  }

  private parseConstStatement(isExported = false): Statement {
    const start = this.advance().span.start;
    const name = this.expect(
      TokenKind.Identifier,
      "Expected a name after 'const'."
    ).lexeme;
    const typeAnnotation = this.parseOptionalTypeAnnotation();
    this.expect(TokenKind.Equals, "Expected '=' in a const declaration.");
    const initializer = this.parseExpression();

    return new ConstStatement(
      name,
      typeAnnotation,
      initializer,
      this.spanFrom(start),
      isExported
    );
  }

  private parseDoStatement(): Statement {
    const start = this.advance().span.start;
    const body = this.parseBlock([]);
    this.expect(TokenKind.EndKeyword, "Expected 'end' to close the do block.");

    return new DoStatement(body, this.spanFrom(start));
  }

  private parseWhileStatement(): Statement {
    const start = this.advance().span.start;
    const condition = this.parseExpression();
    this.expect(
      TokenKind.DoKeyword,
      "Expected 'do' after the while condition."
    );
    const body = this.parseBlock([]);
    this.expect(
      TokenKind.EndKeyword,
      "Expected 'end' to close the while statement."
    );

    return new WhileStatement(condition, body, this.spanFrom(start));
  }

  private parseRepeatStatement(): Statement {
    const start = this.advance().span.start;
    const body = this.parseBlock([TokenKind.UntilKeyword]);
    this.expect(
      TokenKind.UntilKeyword,
      "Expected 'until' to close the repeat statement."
    );
    const condition = this.parseExpression();

    return new RepeatStatement(body, condition, this.spanFrom(start));
  }

  private parseIfStatement(): Statement {
    const start = this.advance().span.start;
    const clauses: IfClause[] = [];

    const condition = this.parseExpression();
    this.expect(
      TokenKind.ThenKeyword,
      "Expected 'then' after the if condition."
    );
    clauses.push(new IfClause(condition, this.parseBlock([])));

    while (this.match(TokenKind.ElseIfKeyword)) {
      const clauseCondition = this.parseExpression();
      this.expect(
        TokenKind.ThenKeyword,
        "Expected 'then' after the elseif condition."
      );
      clauses.push(new IfClause(clauseCondition, this.parseBlock([])));
    }

    let elseBody: Block | null = null;

    if (this.match(TokenKind.ElseKeyword)) {
      elseBody = this.parseBlock([]);
    }

    this.expect(
      TokenKind.EndKeyword,
      "Expected 'end' to close the if statement."
    );

    return new IfStatement(clauses, elseBody, this.spanFrom(start));
  }

  private parseNumericForStatement(): Statement {
    const start = this.advance().span.start;
    const name = this.expect(
      TokenKind.Identifier,
      "Expected a name after 'for'."
    ).lexeme;
    const typeAnnotation = this.parseOptionalTypeAnnotation();
    this.expect(TokenKind.Equals, "Expected '=' in a numeric for loop.");
    const startExpression = this.parseExpression();
    this.expect(
      TokenKind.Comma,
      "Expected ',' after the initial value of the for loop."
    );
    const endExpression = this.parseExpression();
    let step: Expression | null = null;

    if (this.match(TokenKind.Comma)) {
      step = this.parseExpression();
    }

    this.expect(TokenKind.DoKeyword, "Expected 'do' in the for loop.");
    const body = this.parseBlock([]);
    this.expect(TokenKind.EndKeyword, "Expected 'end' to close the for loop.");

    return new NumericForStatement(
      name,
      typeAnnotation,
      startExpression,
      endExpression,
      step,
      body,
      this.spanFrom(start)
    );
  }

  private parseFunctionDeclaration(
    isLocal: boolean,
    startOverride?: SourcePosition,
    isExported = false
  ): Statement {
    const start = startOverride ?? this.advance().span.start;

    if (this.check(TokenKind.FunctionKeyword)) {
      this.advance();
    }

    const name = this.expect(
      TokenKind.Identifier,
      'Expected a function name.'
    ).lexeme;

    if (this.check(TokenKind.Dot) || this.check(TokenKind.Colon)) {
      this.report(
        'Dotted and method function names are not supported yet.',
        this.current().span
      );
      this.skipToStatementEnd();
    }

    const parameters = this.parseParameterDeclarations();
    const returnType = this.parseOptionalReturnType();
    const body = this.parseBlock([]);
    this.expect(TokenKind.EndKeyword, "Expected 'end' to close the function.");

    return new FunctionDeclaration(
      name,
      parameters,
      returnType,
      body,
      isLocal,
      this.spanFrom(start),
      isExported
    );
  }

  private parseParameterDeclarations(): readonly FunctionParameterDeclaration[] {
    const parameters: FunctionParameterDeclaration[] = [];
    this.expect(
      TokenKind.LeftParenthesis,
      "Expected '(' before the parameter list."
    );

    while (
      !this.check(TokenKind.RightParenthesis) &&
      !this.check(TokenKind.EndOfFile)
    ) {
      const name = this.expect(
        TokenKind.Identifier,
        'Expected a parameter name.'
      ).lexeme;
      parameters.push(
        new FunctionParameterDeclaration(
          name,
          this.parseOptionalTypeAnnotation()
        )
      );

      if (!this.match(TokenKind.Comma)) {
        break;
      }
    }

    this.expect(
      TokenKind.RightParenthesis,
      "Expected ')' after the parameter list."
    );

    return parameters;
  }

  private parseReturnStatement(): Statement {
    const start = this.advance().span.start;
    let value: Expression | null = null;

    if (this.canStartExpression()) {
      value = this.parseExpression();
    }

    return new ReturnStatement(value, this.spanFrom(start));
  }

  private parseBreakStatement(): Statement {
    const start = this.advance().span.start;
    return new BreakStatement(this.spanFrom(start));
  }

  private parseContinueStatement(): Statement {
    const start = this.advance().span.start;
    return new ContinueStatement(this.spanFrom(start));
  }

  private parseAssignmentOrExpressionStatement(): Statement | null {
    const start = this.current().span.start;

    if (!this.canStartExpression()) {
      this.report('Expected a statement.', this.current().span);
      return null;
    }

    const expression = this.parseExpression();
    const compoundOperator = compoundAssignmentOperators.get(
      this.current().kind
    );

    if (this.match(TokenKind.Equals)) {
      const value = this.parseExpression();
      return new AssignmentStatement(expression, value, this.spanFrom(start));
    }

    if (compoundOperator !== undefined) {
      this.advance();

      if (!this.isStableAssignmentTarget(expression)) {
        this.report(
          'Compound assignment is not supported on a target that calls a function.',
          expression.span
        );
      }

      const value = this.parseExpression();
      const combined = new BinaryExpression(
        compoundOperator,
        expression,
        value,
        this.spanFrom(start)
      );

      return new AssignmentStatement(
        expression,
        combined,
        this.spanFrom(start)
      );
    }

    if (expression.kind !== 'CallExpression') {
      this.report(
        'Expected an assignment or a function call.',
        expression.span
      );
    }

    return new ExpressionStatement(expression, this.spanFrom(start));
  }

  private isStableAssignmentTarget(expression: Expression): boolean {
    switch (expression.kind) {
      case 'IdentifierExpression':
        return true;
      case 'MemberExpression':
        return this.isStableAssignmentTarget(expression.target);
      case 'IndexExpression':
        return (
          this.isStableAssignmentTarget(expression.target) &&
          !this.containsCall(expression.index)
        );
      default:
        return false;
    }
  }

  private containsCall(expression: Expression): boolean {
    switch (expression.kind) {
      case 'CallExpression':
        return true;
      case 'BinaryExpression':
        return (
          this.containsCall(expression.left) ||
          this.containsCall(expression.right)
        );
      case 'UnaryExpression':
        return this.containsCall(expression.operand);
      case 'ParenthesizedExpression':
        return this.containsCall(expression.inner);
      case 'MemberExpression':
        return this.containsCall(expression.target);
      case 'IndexExpression':
        return (
          this.containsCall(expression.target) ||
          this.containsCall(expression.index)
        );
      default:
        return false;
    }
  }

  private parseExpression(minimumPrecedence = 1): Expression {
    let left = this.parseUnaryExpression();

    while (true) {
      const operatorInfo = binaryOperatorByToken.get(this.current().kind);

      if (
        operatorInfo === undefined ||
        operatorInfo.precedence < minimumPrecedence
      ) {
        return left;
      }

      const start = left.span.start;
      this.advance();
      const nextPrecedence = operatorInfo.rightAssociative
        ? operatorInfo.precedence
        : operatorInfo.precedence + 1;
      const right = this.parseExpression(nextPrecedence);
      left = new BinaryExpression(
        operatorInfo.operator,
        left,
        right,
        this.spanFrom(start)
      );
    }
  }

  private parseUnaryExpression(): Expression {
    const start = this.current().span.start;

    if (this.match(TokenKind.Minus)) {
      return new UnaryExpression(
        'Negate',
        this.parseExpression(8),
        this.spanFrom(start)
      );
    }

    if (this.match(TokenKind.NotKeyword)) {
      return new UnaryExpression(
        'Not',
        this.parseExpression(8),
        this.spanFrom(start)
      );
    }

    if (this.match(TokenKind.Hash)) {
      return new UnaryExpression(
        'Length',
        this.parseExpression(8),
        this.spanFrom(start)
      );
    }

    return this.parseSuffixedExpression();
  }

  private parseSuffixedExpression(): Expression {
    let expression = this.parsePrimaryExpression();

    while (true) {
      if (this.match(TokenKind.Dot)) {
        const name = this.expect(
          TokenKind.Identifier,
          'Expected a field name.'
        ).lexeme;
        expression = new MemberExpression(
          expression,
          name,
          this.spanFrom(expression.span.start)
        );
        continue;
      }

      if (this.match(TokenKind.LeftBracket)) {
        const index = this.parseExpression();
        this.expect(
          TokenKind.RightBracket,
          "Expected ']' after the index expression."
        );
        expression = new IndexExpression(
          expression,
          index,
          this.spanFrom(expression.span.start)
        );
        continue;
      }

      if (this.match(TokenKind.Colon)) {
        const name = this.expect(
          TokenKind.Identifier,
          'Expected a method name.'
        ).lexeme;
        const argumentsList = this.parseArguments();
        expression = new CallExpression(
          expression,
          argumentsList,
          name,
          this.spanFrom(expression.span.start)
        );
        continue;
      }

      if (this.canStartArguments()) {
        const argumentsList = this.parseArguments();
        expression = new CallExpression(
          expression,
          argumentsList,
          null,
          this.spanFrom(expression.span.start)
        );
        continue;
      }

      return expression;
    }
  }

  private canStartArguments(): boolean {
    return (
      this.check(TokenKind.LeftParenthesis) ||
      this.check(TokenKind.LeftBrace) ||
      this.check(TokenKind.String)
    );
  }

  private parseArguments(): readonly Expression[] {
    if (this.check(TokenKind.String)) {
      const token = this.advance();
      return [new StringLiteral(this.stringValue(token), token.span)];
    }

    if (this.check(TokenKind.LeftBrace)) {
      return [this.parseTableOrArray()];
    }

    this.expect(
      TokenKind.LeftParenthesis,
      "Expected '(' before the arguments."
    );
    const argumentsList: Expression[] = [];

    while (
      !this.check(TokenKind.RightParenthesis) &&
      !this.check(TokenKind.EndOfFile)
    ) {
      argumentsList.push(this.parseExpression());

      if (!this.match(TokenKind.Comma)) {
        break;
      }
    }

    this.expect(
      TokenKind.RightParenthesis,
      "Expected ')' after the arguments."
    );

    return argumentsList;
  }

  private parsePrimaryExpression(): Expression {
    const token = this.current();

    switch (token.kind) {
      case TokenKind.Number:
        this.advance();
        return new NumberLiteral(
          Number(token.lexeme.replaceAll('_', '')),
          token.span
        );
      case TokenKind.String:
        this.advance();
        return new StringLiteral(this.stringValue(token), token.span);
      case TokenKind.InterpolationStart:
        return this.parseInterpolatedString();
      case TokenKind.TrueKeyword:
        this.advance();
        return new BooleanLiteral(true, token.span);
      case TokenKind.FalseKeyword:
        this.advance();
        return new BooleanLiteral(false, token.span);
      case TokenKind.NullKeyword:
        this.advance();
        return new NullLiteral(token.span);
      case TokenKind.Identifier:
        this.advance();
        return new IdentifierExpression(token.lexeme, token.span);
      case TokenKind.LeftParenthesis: {
        const start = this.advance().span.start;
        const inner = this.parseExpression();
        this.expect(
          TokenKind.RightParenthesis,
          "Expected ')' after the expression."
        );
        return new ParenthesizedExpression(inner, this.spanFrom(start));
      }
      case TokenKind.LeftBrace:
        return this.parseTableOrArray();
      case TokenKind.FunctionKeyword:
        return this.parseFunctionExpression();
      case TokenKind.IfKeyword:
        return this.parseIfExpression();
      default:
        this.report('Expected an expression.', token.span);
        this.advance();
        return new NullLiteral(token.span);
    }
  }

  private parseInterpolatedString(): Expression {
    const start = this.advance().span.start;
    const parts: (string | Expression)[] = [
      decodeInterpolatedText(this.previousLexeme()),
    ];

    while (
      !this.check(TokenKind.InterpolationEnd) &&
      !this.check(TokenKind.EndOfFile)
    ) {
      parts.push(this.parseExpression());

      if (this.check(TokenKind.InterpolationMiddle)) {
        parts.push(decodeInterpolatedText(this.advance().lexeme));
        continue;
      }

      break;
    }

    this.expect(
      TokenKind.InterpolationEnd,
      "Expected '`' to close the interpolated string."
    );

    return new InterpolatedStringExpression(parts, this.spanFrom(start));
  }

  private parseFunctionExpression(): Expression {
    const start = this.advance().span.start;
    const parameters: FunctionParameter[] = [];
    this.expect(
      TokenKind.LeftParenthesis,
      "Expected '(' before the parameter list."
    );

    while (
      !this.check(TokenKind.RightParenthesis) &&
      !this.check(TokenKind.EndOfFile)
    ) {
      const name = this.expect(
        TokenKind.Identifier,
        'Expected a parameter name.'
      ).lexeme;
      parameters.push(
        new FunctionParameter(name, this.parseOptionalTypeAnnotation())
      );

      if (!this.match(TokenKind.Comma)) {
        break;
      }
    }

    this.expect(
      TokenKind.RightParenthesis,
      "Expected ')' after the parameter list."
    );
    const returnType = this.parseOptionalReturnType();
    const body = this.parseBlock([]);
    this.expect(TokenKind.EndKeyword, "Expected 'end' to close the function.");

    return new FunctionExpression(
      parameters,
      returnType,
      body,
      this.spanFrom(start)
    );
  }

  private parseIfExpression(): Expression {
    const start = this.advance().span.start;
    const condition = this.parseExpression();
    this.expect(TokenKind.ThenKeyword, "Expected 'then' in an if expression.");
    const thenExpression = this.parseExpression();
    this.expect(TokenKind.ElseKeyword, "Expected 'else' in an if expression.");
    const elseExpression = this.parseExpression();

    return new IfExpression(
      condition,
      thenExpression,
      elseExpression,
      this.spanFrom(start)
    );
  }

  private parseTableOrArray(): Expression {
    const start = this.current().span.start;
    this.expect(TokenKind.LeftBrace, "Expected '{'.");
    const fields: TableField[] = [];
    const elements: Expression[] = [];

    while (
      !this.check(TokenKind.RightBrace) &&
      !this.check(TokenKind.EndOfFile)
    ) {
      if (
        this.check(TokenKind.Identifier) &&
        this.peek(1).kind === TokenKind.Equals
      ) {
        const name = this.advance().lexeme;
        this.advance();
        fields.push(new TableField(name, this.parseExpression()));
      } else {
        elements.push(this.parseExpression());
      }

      if (!this.match(TokenKind.Comma) && !this.match(TokenKind.Semicolon)) {
        break;
      }
    }

    this.expect(TokenKind.RightBrace, "Expected '}' to close the table.");

    if (fields.length > 0 && elements.length > 0) {
      this.report(
        'Mixed table constructors are not supported yet.',
        this.spanFrom(start)
      );
    }

    return fields.length > 0
      ? new TableExpression(fields, this.spanFrom(start))
      : new ArrayExpression(elements, this.spanFrom(start));
  }

  private parseOptionalTypeAnnotation(): TypeNode | null {
    if (!this.match(TokenKind.Colon)) {
      return null;
    }

    return this.parseTypeNode();
  }

  private parseOptionalReturnType(): TypeNode | null {
    if (!this.match(TokenKind.Colon)) {
      return null;
    }

    return this.parseTypeNode();
  }

  private parseTypeNode(): TypeNode {
    const first = this.parseSimpleTypeNode();
    const members: TypeNode[] = [first];

    while (this.match(TokenKind.Pipe)) {
      members.push(this.parseSimpleTypeNode());
    }

    return members.length === 1
      ? first
      : new UnionType(members, this.spanFrom(first.span.start));
  }

  private parseSimpleTypeNode(): TypeNode {
    const start = this.current().span.start;

    if (this.check(TokenKind.String)) {
      const token = this.advance();
      return new LiteralType(this.stringValue(token), token.span);
    }

    if (this.match(TokenKind.TrueKeyword)) {
      return new LiteralType(true, this.spanFrom(start));
    }

    if (this.match(TokenKind.FalseKeyword)) {
      return new LiteralType(false, this.spanFrom(start));
    }

    if (this.check(TokenKind.LeftBrace)) {
      return this.parseTableOrArrayType();
    }

    if (this.check(TokenKind.LeftParenthesis)) {
      return this.parseFunctionType();
    }

    if (this.check(TokenKind.Identifier)) {
      const name = this.advance().lexeme;
      let type: TypeNode = new NamedType(name, this.spanFrom(start));

      if (this.match(TokenKind.QuestionMark)) {
        type = new OptionalType(type, this.spanFrom(start));
      }

      return type;
    }

    if (this.check(TokenKind.NullKeyword)) {
      this.advance();
      return new NamedType('null', this.spanFrom(start));
    }

    this.report('Expected a type.', this.current().span);
    this.advance();
    return new NamedType('unknown', this.spanFrom(start));
  }

  private parseTableOrArrayType(): TypeNode {
    const start = this.current().span.start;
    this.expect(TokenKind.LeftBrace, "Expected '{'.");

    if (
      this.check(TokenKind.Identifier) &&
      this.peek(1).kind === TokenKind.Colon
    ) {
      const fields: TableTypeField[] = [];

      while (
        !this.check(TokenKind.RightBrace) &&
        !this.check(TokenKind.EndOfFile)
      ) {
        const name = this.advance().lexeme;
        this.expect(TokenKind.Colon, "Expected ':' after the field name.");
        fields.push(new TableTypeField(name, this.parseTypeNode()));

        if (!this.match(TokenKind.Comma) && !this.match(TokenKind.Semicolon)) {
          break;
        }
      }

      this.expect(
        TokenKind.RightBrace,
        "Expected '}' to close the table type."
      );
      return new TableType(fields, this.spanFrom(start));
    }

    if (this.check(TokenKind.RightBrace)) {
      this.advance();
      return new TableType([], this.spanFrom(start));
    }

    const element = this.parseTypeNode();
    this.expect(TokenKind.RightBrace, "Expected '}' to close the array type.");

    return new ArrayType(element, this.spanFrom(start));
  }

  private parseFunctionType(): TypeNode {
    const start = this.current().span.start;
    this.expect(TokenKind.LeftParenthesis, "Expected '('.");
    const parameters: FunctionTypeParameter[] = [];

    while (
      !this.check(TokenKind.RightParenthesis) &&
      !this.check(TokenKind.EndOfFile)
    ) {
      if (
        this.check(TokenKind.Identifier) &&
        this.peek(1).kind === TokenKind.Colon
      ) {
        const name = this.advance().lexeme;
        this.advance();
        parameters.push(new FunctionTypeParameter(name, this.parseTypeNode()));
      } else {
        parameters.push(new FunctionTypeParameter(null, this.parseTypeNode()));
      }

      if (!this.match(TokenKind.Comma)) {
        break;
      }
    }

    this.expect(
      TokenKind.RightParenthesis,
      "Expected ')' after the parameter types."
    );
    this.expect(TokenKind.Arrow, "Expected '->' before the return type.");
    const returnType = this.parseTypeNode();

    return new FunctionType(parameters, returnType, this.spanFrom(start));
  }

  private previousLexeme(): string {
    const index = Math.max(this.tokenIndex - 1, 0);
    return this.tokens[index]?.lexeme ?? '';
  }

  private checkContextualKeyword(name: string): boolean {
    return this.check(TokenKind.Identifier) && this.current().lexeme === name;
  }

  private expectContextualKeyword(name: string, message: string): Token {
    if (this.checkContextualKeyword(name)) {
      return this.advance();
    }

    this.report(message, this.current().span);
    return this.current();
  }

  private canStartExpression(): boolean {
    switch (this.current().kind) {
      case TokenKind.Number:
      case TokenKind.String:
      case TokenKind.Identifier:
      case TokenKind.TrueKeyword:
      case TokenKind.FalseKeyword:
      case TokenKind.NullKeyword:
      case TokenKind.LeftParenthesis:
      case TokenKind.LeftBrace:
      case TokenKind.FunctionKeyword:
      case TokenKind.IfKeyword:
      case TokenKind.Minus:
      case TokenKind.NotKeyword:
      case TokenKind.Hash:
        return true;
      default:
        return false;
    }
  }

  private stringValue(token: Token): string {
    return stringValueOf(token.lexeme);
  }

  private skipToStatementEnd(): void {
    while (
      !this.check(TokenKind.EndOfFile) &&
      !this.check(TokenKind.Semicolon) &&
      !statementTerminators.includes(this.current().kind)
    ) {
      this.advance();
    }
  }

  private current(): Token {
    return this.tokens[this.tokenIndex] ?? this.lastToken();
  }

  private peek(distance: number): Token {
    const index = Math.min(this.tokenIndex + distance, this.tokens.length - 1);
    return this.tokens[index] ?? this.lastToken();
  }

  private lastToken(): Token {
    const token = this.tokens[this.tokens.length - 1];

    if (token === undefined) {
      throw new Error('The token stream must contain an end of file token.');
    }

    return token;
  }

  private check(kind: TokenKind): boolean {
    return this.current().kind === kind;
  }

  private match(kind: TokenKind): boolean {
    if (!this.check(kind)) {
      return false;
    }

    this.advance();
    return true;
  }

  private advance(): Token {
    const token = this.current();

    if (!this.check(TokenKind.EndOfFile)) {
      this.tokenIndex += 1;
    }

    return token;
  }

  private expect(kind: TokenKind, message: string): Token {
    if (this.check(kind)) {
      return this.advance();
    }

    this.report(message, this.current().span);
    return this.current();
  }

  private report(message: string, span: SourceSpan): void {
    this.diagnostics.error(
      message,
      span,
      this.current().kind === TokenKind.EndOfFile
    );
  }

  private spanFrom(start: SourcePosition): SourceSpan {
    return new SourceSpan(start, this.previousEnd());
  }

  private previousEnd(): SourcePosition {
    const index = Math.max(this.tokenIndex - 1, 0);
    const token = this.tokens[index];

    return token?.span.end ?? this.current().span.end;
  }
}
