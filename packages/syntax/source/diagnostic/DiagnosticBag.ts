import { Diagnostic } from './Diagnostic.js';
import { SourceSpan } from '../text/SourceSpan.js';

export class DiagnosticBag {
  private readonly collected: Diagnostic[] = [];

  public get diagnostics(): readonly Diagnostic[] {
    return this.collected;
  }

  public get hasErrors(): boolean {
    return this.collected.some((diagnostic) => diagnostic.severity === 'error');
  }

  public error(message: string, span: SourceSpan, incomplete = false): void {
    this.collected.push(new Diagnostic('error', message, span, incomplete));
  }

  public warning(message: string, span: SourceSpan): void {
    this.collected.push(new Diagnostic('warning', message, span));
  }

  public addAll(diagnostics: readonly Diagnostic[]): void {
    this.collected.push(...diagnostics);
  }
}
