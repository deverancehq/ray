import { describe, expect, it } from 'vitest';
import { Lexer } from '../../source/lexer/Lexer.js';
import { TokenKind } from '../../source/token/TokenKind.js';

const tokenize = (source: string) => new Lexer(source).tokenize();

const tokenKinds = (source: string): TokenKind[] =>
  tokenize(source).tokens.map((token) => token.kind);

const tokenLexemes = (source: string): string[] =>
  tokenize(source).tokens.map((token) => token.lexeme);

describe('Lexer identifiers and keywords', () => {
  it('lexes an identifier', () => {
    expect(tokenKinds('value')).toEqual([
      TokenKind.Identifier,
      TokenKind.EndOfFile,
    ]);
  });

  it('lexes identifiers with digits and underscores', () => {
    expect(tokenKinds('_value_1')).toEqual([
      TokenKind.Identifier,
      TokenKind.EndOfFile,
    ]);
  });

  it('lexes every keyword', () => {
    expect(tokenKinds('local function end')).toEqual([
      TokenKind.LocalKeyword,
      TokenKind.FunctionKeyword,
      TokenKind.EndKeyword,
      TokenKind.EndOfFile,
    ]);
  });

  it('does not confuse keywords with identifiers', () => {
    expect(tokenKinds('locally function_end')).toEqual([
      TokenKind.Identifier,
      TokenKind.Identifier,
      TokenKind.EndOfFile,
    ]);
  });
});

describe('Lexer numbers', () => {
  it('lexes decimal integers and floats', () => {
    expect(tokenLexemes('42 3.5')).toEqual(['42', '3.5', '']);
  });

  it('lexes exponents', () => {
    expect(tokenKinds('1e10 2.5E-3')).toEqual([
      TokenKind.Number,
      TokenKind.Number,
      TokenKind.EndOfFile,
    ]);
  });

  it('lexes hexadecimal and binary literals', () => {
    expect(tokenLexemes('0xFF 0b1010')).toEqual(['0xFF', '0b1010', '']);
  });

  it('lexes numeric separators', () => {
    expect(tokenKinds('1_000_000')).toEqual([
      TokenKind.Number,
      TokenKind.EndOfFile,
    ]);
  });

  it('stops a number before concat', () => {
    expect(tokenKinds('1..2')).toEqual([
      TokenKind.Number,
      TokenKind.DoubleDot,
      TokenKind.Number,
      TokenKind.EndOfFile,
    ]);
  });

  it('reports a malformed hexadecimal literal', () => {
    const result = tokenize('0x');
    expect(result.hasErrors).toBe(true);
    expect(result.diagnostics[0]?.message).toContain('at least one digit');
  });

  it('reports a malformed exponent', () => {
    const result = tokenize('1e');
    expect(result.hasErrors).toBe(true);
    expect(result.diagnostics[0]?.message).toContain('exponent');
  });
});

describe('Lexer strings', () => {
  it('lexes both quote styles', () => {
    expect(tokenKinds('"a" \'b\'')).toEqual([
      TokenKind.String,
      TokenKind.String,
      TokenKind.EndOfFile,
    ]);
  });

  it('keeps the quotes in the lexeme', () => {
    expect(tokenLexemes('"hello"')).toEqual(['"hello"', '']);
  });

  it('accepts valid escape sequences', () => {
    const result = tokenize('"a\\n\\t\\\\\\"\\65\\x41\\u{1F600}\\z   b"');
    expect(result.hasErrors).toBe(false);
  });

  it('reports an invalid escape sequence', () => {
    const result = tokenize('"\\q"');
    expect(result.hasErrors).toBe(true);
    expect(result.diagnostics[0]?.message).toContain('Invalid escape sequence');
  });

  it('reports an unterminated string on a newline', () => {
    const result = tokenize('"abc\ndef"');
    expect(result.hasErrors).toBe(true);
    expect(result.diagnostics[0]?.message).toContain('Unterminated string');
  });

  it('lexes long strings', () => {
    expect(tokenLexemes('[[hello]]')).toEqual(['[[hello]]', '']);
  });

  it('lexes long strings with levels', () => {
    expect(tokenLexemes('[==[a]]b]==]')).toEqual(['[==[a]]b]==]', '']);
  });

  it('lexes a long string that spans lines', () => {
    expect(tokenKinds('[[line one\nline two]]')).toEqual([
      TokenKind.String,
      TokenKind.EndOfFile,
    ]);
  });

  it('reports an unterminated long string', () => {
    const result = tokenize('[[abc');
    expect(result.hasErrors).toBe(true);
    expect(result.diagnostics[0]?.message).toContain(
      'Unterminated long string'
    );
  });

  it('distinguishes an index from a long string', () => {
    expect(tokenKinds('[1]')).toEqual([
      TokenKind.LeftBracket,
      TokenKind.Number,
      TokenKind.RightBracket,
      TokenKind.EndOfFile,
    ]);
  });
});

describe('Lexer comments', () => {
  it('skips a line comment', () => {
    expect(tokenKinds('1 -- comment\n2')).toEqual([
      TokenKind.Number,
      TokenKind.Number,
      TokenKind.EndOfFile,
    ]);
  });

  it('skips a block comment', () => {
    expect(tokenKinds('1 --[[ block ]] 2')).toEqual([
      TokenKind.Number,
      TokenKind.Number,
      TokenKind.EndOfFile,
    ]);
  });

  it('skips a block comment with levels', () => {
    expect(tokenKinds('1 --[==[ ]] ]==] 2')).toEqual([
      TokenKind.Number,
      TokenKind.Number,
      TokenKind.EndOfFile,
    ]);
  });

  it('keeps tokens after a comment that ends the file', () => {
    expect(tokenKinds('1 -- comment')).toEqual([
      TokenKind.Number,
      TokenKind.EndOfFile,
    ]);
  });
});

describe('Lexer punctuation', () => {
  it('lexes single character punctuation', () => {
    expect(tokenKinds('( ) { } [ ] , ; : . # @ ? & |')).toEqual([
      TokenKind.LeftParenthesis,
      TokenKind.RightParenthesis,
      TokenKind.LeftBrace,
      TokenKind.RightBrace,
      TokenKind.LeftBracket,
      TokenKind.RightBracket,
      TokenKind.Comma,
      TokenKind.Semicolon,
      TokenKind.Colon,
      TokenKind.Dot,
      TokenKind.Hash,
      TokenKind.At,
      TokenKind.QuestionMark,
      TokenKind.Ampersand,
      TokenKind.Pipe,
      TokenKind.EndOfFile,
    ]);
  });

  it('lexes the longest operators first', () => {
    expect(tokenKinds('... ..= .. .')).toEqual([
      TokenKind.TripleDot,
      TokenKind.DoubleDotEquals,
      TokenKind.DoubleDot,
      TokenKind.Dot,
      TokenKind.EndOfFile,
    ]);
  });

  it('lexes division forms', () => {
    expect(tokenKinds('/ // /= //=')).toEqual([
      TokenKind.Slash,
      TokenKind.DoubleSlash,
      TokenKind.SlashEquals,
      TokenKind.DoubleSlashEquals,
      TokenKind.EndOfFile,
    ]);
  });

  it('lexes compound assignments', () => {
    expect(tokenKinds('+= -= *= %= ^= ..=')).toEqual([
      TokenKind.PlusEquals,
      TokenKind.MinusEquals,
      TokenKind.StarEquals,
      TokenKind.PercentEquals,
      TokenKind.CaretEquals,
      TokenKind.DoubleDotEquals,
      TokenKind.EndOfFile,
    ]);
  });

  it('lexes comparisons', () => {
    expect(tokenKinds('== ~= < <= > >=')).toEqual([
      TokenKind.DoubleEquals,
      TokenKind.TildeEquals,
      TokenKind.LessThan,
      TokenKind.LessThanEquals,
      TokenKind.GreaterThan,
      TokenKind.GreaterThanEquals,
      TokenKind.EndOfFile,
    ]);
  });

  it('lexes the arrow, double colon and at sign', () => {
    expect(tokenKinds('-> :: @')).toEqual([
      TokenKind.Arrow,
      TokenKind.DoubleColon,
      TokenKind.At,
      TokenKind.EndOfFile,
    ]);
  });

  it('reports an unknown character', () => {
    const result = tokenize('$');
    expect(result.hasErrors).toBe(true);
    expect(result.diagnostics[0]?.message).toContain('Unexpected character');
  });

  it('reports a lone tilde', () => {
    const result = tokenize('~');
    expect(result.hasErrors).toBe(true);
  });
});

describe('Lexer interpolation', () => {
  it('lexes an interpolated string into parts', () => {
    expect(tokenKinds('`value: {x}`')).toEqual([
      TokenKind.InterpolationStart,
      TokenKind.Identifier,
      TokenKind.InterpolationEnd,
      TokenKind.EndOfFile,
    ]);
  });

  it('keeps the text chunks as lexemes', () => {
    const tokens = tokenize('`a{b}c{d}e`').tokens;
    expect(tokens[0]?.lexeme).toBe('a');
    expect(tokens[2]?.lexeme).toBe('c');
    expect(tokens[4]?.lexeme).toBe('e');
  });

  it('lexes a quoted string without interpolation as a plain string', () => {
    expect(tokenKinds('`plain`')).toEqual([
      TokenKind.InterpolationStart,
      TokenKind.InterpolationEnd,
      TokenKind.EndOfFile,
    ]);
  });

  it('lexes nested braces inside an interpolation', () => {
    expect(tokenKinds('`{ { x = 1 }.x }`')).toEqual([
      TokenKind.InterpolationStart,
      TokenKind.LeftBrace,
      TokenKind.Identifier,
      TokenKind.Equals,
      TokenKind.Number,
      TokenKind.RightBrace,
      TokenKind.Dot,
      TokenKind.Identifier,
      TokenKind.InterpolationEnd,
      TokenKind.EndOfFile,
    ]);
  });

  it('reports an unterminated interpolated string', () => {
    const result = tokenize('`value: {x}');
    expect(result.hasErrors).toBe(true);
    expect(result.diagnostics[0]?.message).toContain(
      'Unterminated interpolated string'
    );
  });
});

describe('Lexer positions', () => {
  it('tracks line and column', () => {
    const tokens = tokenize('a\n  b').tokens;
    expect(tokens[1]?.span.start.line).toBe(2);
    expect(tokens[1]?.span.start.column).toBe(3);
  });

  it('tracks offsets', () => {
    const tokens = tokenize('abc def').tokens;
    expect(tokens[0]?.span.start.offset).toBe(0);
    expect(tokens[1]?.span.start.offset).toBe(4);
    expect(tokens[1]?.span.end.offset).toBe(7);
  });

  it('marks the end of file at the end of the source', () => {
    const tokens = tokenize('abc').tokens;
    expect(tokens[1]?.span.start.offset).toBe(3);
  });
});
