import { DiagnosticBag } from '../diagnostic/DiagnosticBag.js';
import { SourcePosition } from '../text/SourcePosition.js';
import { SourceSpan } from '../text/SourceSpan.js';
import { Token } from '../token/Token.js';
import { TokenKind } from '../token/TokenKind.js';
import { keywordKinds } from '../token/keywordKinds.js';
import { LexerResult } from './LexerResult.js';

export class Lexer {
  private readonly diagnostics = new DiagnosticBag();
  private readonly tokens: Token[] = [];
  private offset = 0;
  private line = 1;
  private column = 1;

  constructor(private readonly source: string) {}

  public tokenize(): LexerResult {
    while (!this.isAtEnd()) {
      this.skipTrivia();

      if (this.isAtEnd()) {
        break;
      }

      this.scanToken(this.currentPosition());
    }

    const endPosition = this.currentPosition();
    this.tokens.push(
      new Token(
        TokenKind.EndOfFile,
        '',
        new SourceSpan(endPosition, endPosition)
      )
    );

    return new LexerResult(this.tokens, this.diagnostics.diagnostics);
  }

  private scanToken(start: SourcePosition): void {
    const character = this.advance();

    if (this.isIdentifierStart(character)) {
      this.scanIdentifier(start);
      return;
    }

    if (this.isDecimalDigit(character)) {
      this.scanNumber(start);
      return;
    }

    if (character === '"' || character === "'") {
      this.scanQuotedString(start, character);
      return;
    }

    if (character === '[') {
      this.scanBracketOrLongString(start);
      return;
    }

    if (character === '`') {
      this.scanInterpolatedString(start);
      return;
    }

    this.scanPunctuation(start, character);
  }

  private scanIdentifier(start: SourcePosition): void {
    while (!this.isAtEnd() && this.isIdentifierPart(this.currentCharacter())) {
      this.advance();
    }

    const lexeme = this.source.slice(start.offset, this.offset);
    const keywordKind = keywordKinds.get(lexeme);

    this.emit(keywordKind ?? TokenKind.Identifier, start);
  }

  private scanNumber(start: SourcePosition): void {
    if (this.currentCharacter() === 'x' || this.currentCharacter() === 'X') {
      this.advance();
      this.scanDigitRun(
        start,
        (character) => this.isHexadecimalDigit(character),
        0
      );
    } else if (
      this.currentCharacter() === 'b' ||
      this.currentCharacter() === 'B'
    ) {
      this.advance();
      this.scanDigitRun(
        start,
        (character) => character === '0' || character === '1',
        0
      );
    } else {
      this.scanDecimalRun(start);
    }

    if (!this.isAtEnd() && this.isIdentifierPart(this.currentCharacter())) {
      this.report('Malformed number literal.', start);
    }

    this.emit(TokenKind.Number, start);
  }

  private scanDigitRun(
    start: SourcePosition,
    isDigit: (character: string) => boolean,
    initialDigitCount: number
  ): void {
    let digitCount = initialDigitCount;

    while (!this.isAtEnd()) {
      const character = this.currentCharacter();

      if (isDigit(character)) {
        digitCount += 1;
        this.advance();
        continue;
      }

      if (character === '_') {
        this.advance();
        continue;
      }

      break;
    }

    if (digitCount === 0) {
      this.report('Expected at least one digit in number literal.', start);
    }
  }

  private scanDecimalRun(start: SourcePosition): void {
    this.scanDigitRun(start, (character) => this.isDecimalDigit(character), 1);

    if (
      this.currentCharacter() === '.' &&
      this.isDecimalDigit(this.peekCharacter())
    ) {
      this.advance();
      this.scanDigitRun(
        start,
        (character) => this.isDecimalDigit(character),
        0
      );
    }

    if (this.currentCharacter() === 'e' || this.currentCharacter() === 'E') {
      this.advance();

      if (this.currentCharacter() === '+' || this.currentCharacter() === '-') {
        this.advance();
      }

      if (!this.isDecimalDigit(this.currentCharacter())) {
        this.report('Malformed number literal: expected an exponent.', start);
        return;
      }

      this.scanDigitRun(
        start,
        (character) => this.isDecimalDigit(character),
        0
      );
    }
  }

  private scanQuotedString(start: SourcePosition, quote: string): void {
    while (!this.isAtEnd()) {
      const character = this.currentCharacter();

      if (character === quote) {
        this.advance();
        this.emit(TokenKind.String, start);
        return;
      }

      if (character === '\n') {
        break;
      }

      if (character === '\\') {
        this.advance();
        this.scanEscape(start);
        continue;
      }

      this.advance();
    }

    this.report('Unterminated string literal.', start);
    this.emit(TokenKind.String, start);
  }

  private scanEscape(start: SourcePosition): void {
    if (this.isAtEnd()) {
      return;
    }

    const character = this.advance();

    switch (character) {
      case 'a':
      case 'b':
      case 'f':
      case 'n':
      case 'r':
      case 't':
      case 'v':
      case '\\':
      case '"':
      case "'":
      case '\n':
        return;
      case 'z':
        while (!this.isAtEnd() && this.isWhitespace(this.currentCharacter())) {
          this.advance();
        }
        return;
      case 'x':
        this.consumeHexadecimalDigits(start, 2);
        return;
      case 'u':
        this.scanUnicodeEscape(start);
        return;
      default:
        if (this.isDecimalDigit(character)) {
          this.scanDecimalEscape(start, character);
          return;
        }

        this.report(`Invalid escape sequence '\\${character}'.`, start);
    }
  }

  private scanUnicodeEscape(start: SourcePosition): void {
    if (this.currentCharacter() !== '{') {
      this.report("Expected '{' after '\\u'.", start);
      return;
    }

    this.advance();

    const digitCount = this.consumeHexadecimalDigits(start, -1);

    if (digitCount === 0) {
      this.report('Expected hexadecimal digits in unicode escape.', start);
    }

    if (this.currentCharacter() !== '}') {
      this.report("Expected '}' to close unicode escape.", start);
      return;
    }

    this.advance();
  }

  private scanDecimalEscape(start: SourcePosition, firstDigit: string): void {
    let digits = firstDigit;
    let remaining = 2;

    while (
      remaining > 0 &&
      this.isDecimalDigit(this.currentCharacter()) &&
      digits.length < 3
    ) {
      digits += this.advance();
      remaining -= 1;
    }

    const value = Number.parseInt(digits, 10);

    if (value > 255) {
      this.report('Decimal escape value must be at most 255.', start);
    }
  }

  private consumeHexadecimalDigits(
    start: SourcePosition,
    expected: number
  ): number {
    let digitCount = 0;

    while (this.isHexadecimalDigit(this.currentCharacter())) {
      this.advance();
      digitCount += 1;

      if (expected > 0 && digitCount === expected) {
        return digitCount;
      }
    }

    if (expected > 0 && digitCount !== expected) {
      this.report(
        `Expected ${expected} hexadecimal digits, found ${digitCount}.`,
        start
      );
    }

    return digitCount;
  }

  private scanBracketOrLongString(start: SourcePosition): void {
    const level = this.longBracketLevelAt(this.offset - 1);

    if (level < 0) {
      this.emit(TokenKind.LeftBracket, start);
      return;
    }

    this.advanceTimes(level + 1);
    this.scanLongStringBody(start, level);
    this.emit(TokenKind.String, start);
  }

  private scanLongStringBody(start: SourcePosition, level: number): void {
    if (this.currentCharacter() === '\r') {
      this.advance();
    }

    if (this.currentCharacter() === '\n') {
      this.advance();
    }

    while (!this.isAtEnd()) {
      if (this.currentCharacter() === ']' && this.closesLongBracket(level)) {
        this.advanceTimes(level + 2);
        return;
      }

      this.advance();
    }

    this.report('Unterminated long string literal.', start);
  }

  private longBracketLevelAt(offset: number): number {
    if (this.characterAt(offset) !== '[') {
      return -1;
    }

    let lookahead = offset + 1;
    let level = 0;

    while (this.characterAt(lookahead) === '=') {
      level += 1;
      lookahead += 1;
    }

    return this.characterAt(lookahead) === '[' ? level : -1;
  }

  private closesLongBracket(level: number): boolean {
    let lookahead = this.offset + 1;
    let seen = 0;

    while (this.characterAt(lookahead) === '=') {
      seen += 1;
      lookahead += 1;
    }

    return seen === level && this.characterAt(lookahead) === ']';
  }

  private scanInterpolatedString(openStart: SourcePosition): void {
    let text = '';
    let textStart = this.currentPosition();
    let isFirst = true;

    while (!this.isAtEnd()) {
      const character = this.currentCharacter();

      if (character === '\\') {
        text += this.advance();

        if (!this.isAtEnd()) {
          text += this.advance();
        }

        continue;
      }

      if (character === '{') {
        this.advance();
        this.pushToken(
          isFirst
            ? TokenKind.InterpolationStart
            : TokenKind.InterpolationMiddle,
          text,
          textStart
        );
        isFirst = false;
        this.scanInterpolationOperand(openStart);
        text = '';
        textStart = this.currentPosition();
        continue;
      }

      if (character === '`') {
        this.advance();

        if (isFirst) {
          this.pushToken(TokenKind.InterpolationStart, text, textStart);
          this.pushToken(
            TokenKind.InterpolationEnd,
            '',
            this.currentPosition()
          );
        } else {
          this.pushToken(TokenKind.InterpolationEnd, text, textStart);
        }

        return;
      }

      text += character;
      this.advance();
    }

    this.report('Unterminated interpolated string.', openStart);
    this.pushToken(
      isFirst ? TokenKind.InterpolationStart : TokenKind.InterpolationEnd,
      text,
      textStart
    );
  }

  private scanInterpolationOperand(openStart: SourcePosition): void {
    let depth = 1;

    while (!this.isAtEnd() && depth > 0) {
      this.skipTrivia();

      if (this.isAtEnd()) {
        break;
      }

      if (this.currentCharacter() === '}') {
        if (depth === 1) {
          depth = 0;
          this.advance();
          break;
        }

        depth -= 1;
        this.scanToken(this.currentPosition());
        continue;
      }

      if (this.currentCharacter() === '{') {
        depth += 1;
      }

      this.scanToken(this.currentPosition());
    }

    if (depth > 0) {
      this.report('Unterminated interpolation.', openStart);
    }
  }

  private pushToken(
    kind: TokenKind,
    lexeme: string,
    start: SourcePosition
  ): void {
    this.tokens.push(
      new Token(kind, lexeme, new SourceSpan(start, this.currentPosition()))
    );
  }

  private scanPunctuation(start: SourcePosition, character: string): void {
    switch (character) {
      case '(':
        this.emit(TokenKind.LeftParenthesis, start);
        return;
      case ')':
        this.emit(TokenKind.RightParenthesis, start);
        return;
      case '{':
        this.emit(TokenKind.LeftBrace, start);
        return;
      case '}':
        this.emit(TokenKind.RightBrace, start);
        return;
      case ']':
        this.emit(TokenKind.RightBracket, start);
        return;
      case ',':
        this.emit(TokenKind.Comma, start);
        return;
      case ';':
        this.emit(TokenKind.Semicolon, start);
        return;
      case '#':
        this.emit(TokenKind.Hash, start);
        return;
      case '@':
        this.emit(TokenKind.At, start);
        return;
      case '?':
        this.emit(TokenKind.QuestionMark, start);
        return;
      case '&':
        this.emit(TokenKind.Ampersand, start);
        return;
      case '|':
        this.emit(TokenKind.Pipe, start);
        return;
      case ':':
        if (this.matchNext(':')) {
          this.emit(TokenKind.DoubleColon, start);
          return;
        }

        this.emit(TokenKind.Colon, start);
        return;
      case '-':
        if (this.matchNext('=')) {
          this.emit(TokenKind.MinusEquals, start);
          return;
        }

        if (this.matchNext('>')) {
          this.emit(TokenKind.Arrow, start);
          return;
        }

        this.emit(TokenKind.Minus, start);
        return;
      case '+':
        this.emit(
          this.matchNext('=') ? TokenKind.PlusEquals : TokenKind.Plus,
          start
        );
        return;
      case '*':
        this.emit(
          this.matchNext('=') ? TokenKind.StarEquals : TokenKind.Star,
          start
        );
        return;
      case '/':
        if (this.matchNext('/')) {
          this.emit(
            this.matchNext('=')
              ? TokenKind.DoubleSlashEquals
              : TokenKind.DoubleSlash,
            start
          );
          return;
        }

        this.emit(
          this.matchNext('=') ? TokenKind.SlashEquals : TokenKind.Slash,
          start
        );
        return;
      case '%':
        this.emit(
          this.matchNext('=') ? TokenKind.PercentEquals : TokenKind.Percent,
          start
        );
        return;
      case '^':
        this.emit(
          this.matchNext('=') ? TokenKind.CaretEquals : TokenKind.Caret,
          start
        );
        return;
      case '=':
        this.emit(
          this.matchNext('=') ? TokenKind.DoubleEquals : TokenKind.Equals,
          start
        );
        return;
      case '~':
        if (this.matchNext('=')) {
          this.emit(TokenKind.TildeEquals, start);
          return;
        }

        this.report("Unexpected character '~'.", start);
        return;
      case '<':
        this.emit(
          this.matchNext('=') ? TokenKind.LessThanEquals : TokenKind.LessThan,
          start
        );
        return;
      case '>':
        this.emit(
          this.matchNext('=')
            ? TokenKind.GreaterThanEquals
            : TokenKind.GreaterThan,
          start
        );
        return;
      case '.':
        if (this.matchNext('.')) {
          if (this.matchNext('.')) {
            this.emit(TokenKind.TripleDot, start);
            return;
          }

          this.emit(
            this.matchNext('=')
              ? TokenKind.DoubleDotEquals
              : TokenKind.DoubleDot,
            start
          );
          return;
        }

        this.emit(TokenKind.Dot, start);
        return;
      default:
        this.report(`Unexpected character '${character}'.`, start);
    }
  }

  private skipTrivia(): void {
    while (!this.isAtEnd()) {
      const character = this.currentCharacter();

      if (this.isWhitespace(character)) {
        this.advance();
        continue;
      }

      if (character === '-' && this.peekCharacter() === '-') {
        this.advanceTimes(2);
        this.skipComment();
        continue;
      }

      return;
    }
  }

  private skipComment(): void {
    const level = this.longBracketLevelAt(this.offset);

    if (level >= 0) {
      this.advanceTimes(level + 2);
      this.scanLongStringBody(this.currentPosition(), level);
      return;
    }

    while (!this.isAtEnd() && this.currentCharacter() !== '\n') {
      this.advance();
    }
  }

  private emit(kind: TokenKind, start: SourcePosition): void {
    const lexeme = this.source.slice(start.offset, this.offset);
    this.tokens.push(
      new Token(kind, lexeme, new SourceSpan(start, this.currentPosition()))
    );
  }

  private report(message: string, start: SourcePosition): void {
    this.diagnostics.error(
      message,
      new SourceSpan(start, this.currentPosition())
    );
  }

  private currentPosition(): SourcePosition {
    return new SourcePosition(this.offset, this.line, this.column);
  }

  private isAtEnd(): boolean {
    return this.offset >= this.source.length;
  }

  private currentCharacter(): string {
    return this.characterAt(this.offset);
  }

  private peekCharacter(): string {
    return this.characterAt(this.offset + 1);
  }

  private characterAt(offset: number): string {
    return this.source[offset] ?? '';
  }

  private advance(): string {
    const character = this.characterAt(this.offset);

    if (character === '') {
      return '';
    }

    this.offset += 1;

    if (character === '\n') {
      this.line += 1;
      this.column = 1;
    } else {
      this.column += 1;
    }

    return character;
  }

  private advanceTimes(count: number): void {
    for (let index = 0; index < count; index += 1) {
      this.advance();
    }
  }

  private matchNext(expected: string): boolean {
    if (this.currentCharacter() !== expected) {
      return false;
    }

    this.advance();
    return true;
  }

  private isWhitespace(character: string): boolean {
    return (
      character === ' ' ||
      character === '\t' ||
      character === '\r' ||
      character === '\n' ||
      character === '\f' ||
      character === '\v'
    );
  }

  private isIdentifierStart(character: string): boolean {
    return /[A-Za-z_]/.test(character);
  }

  private isIdentifierPart(character: string): boolean {
    return /[A-Za-z0-9_]/.test(character);
  }

  private isDecimalDigit(character: string): boolean {
    return character >= '0' && character <= '9' && character !== '';
  }

  private isHexadecimalDigit(character: string): boolean {
    return /[0-9A-Fa-f]/.test(character);
  }
}
