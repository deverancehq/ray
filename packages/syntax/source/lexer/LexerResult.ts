import { Diagnostic } from '../diagnostic/Diagnostic.js';
import { Token } from '../token/Token.js';

export class LexerResult {
  constructor(
    public readonly tokens: readonly Token[],
    public readonly diagnostics: readonly Diagnostic[]
  ) {}

  public get hasErrors(): boolean {
    return this.diagnostics.some(
      (diagnostic) => diagnostic.severity === 'error'
    );
  }
}
