import { SourceSpan } from '../text/SourceSpan.js';

export type DiagnosticSeverity = 'error' | 'warning';

export class Diagnostic {
  constructor(
    public readonly severity: DiagnosticSeverity,
    public readonly message: string,
    public readonly span: SourceSpan,
    public readonly incomplete: boolean = false
  ) {}

  public format(fileName: string): string {
    const location = `${fileName}:${this.span.start.line}:${this.span.start.column}`;
    return `${location}: ${this.severity}: ${this.message}`;
  }
}
