import { SourceSpan } from '../text/SourceSpan.js';
import { TokenKind } from './TokenKind.js';

export class Token {
  constructor(
    public readonly kind: TokenKind,
    public readonly lexeme: string,
    public readonly span: SourceSpan
  ) {}

  public is(kind: TokenKind): boolean {
    return this.kind === kind;
  }
}
