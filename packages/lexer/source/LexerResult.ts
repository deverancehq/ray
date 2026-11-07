import { Diagnostic, Token } from '@ray/syntax';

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
