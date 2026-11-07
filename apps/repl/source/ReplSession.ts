import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { Compiler } from '@ray/compiler';
import { Parser as RayParser } from '@ray/parser';
import { Lexer } from '@ray/lexer';
import { Diagnostic } from '@ray/syntax';

export class ReplEvaluation {
  constructor(
    public readonly diagnostics: readonly string[],
    public readonly output: string,
    public readonly needsMoreInput: boolean
  ) {}

  public get hasErrors(): boolean {
    return this.diagnostics.length > 0;
  }
}

class ReplEntry {
  constructor(
    public readonly display: string,
    public readonly executable: string,
    public readonly leadingLines: number
  ) {}
}

const syntaxDiagnosticsOf = (source: string): readonly Diagnostic[] => {
  const lexerResult = new Lexer(source).tokenize();
  const parserResult = new RayParser(lexerResult.tokens).parseProgram();

  return [...lexerResult.diagnostics, ...parserResult.diagnostics];
};

const canBeCompleted = (diagnostic: Diagnostic): boolean =>
  diagnostic.incomplete;

export class ReplSession {
  private readonly entries: ReplEntry[] = [];
  private previousOutput = '';
  private evaluationCount = 0;
  private wrapperCount = 0;

  public constructor(
    private readonly compiler: Compiler = new Compiler(),
    private readonly workingDirectory: string = mkdtempSync(
      join(tmpdir(), 'ray-repl-')
    )
  ) {}

  public get history(): readonly string[] {
    return this.entries.map((entry) => entry.display);
  }

  public get source(): string {
    return this.history.join('\n');
  }

  public reset(): void {
    this.entries.length = 0;
    this.previousOutput = '';
  }

  public dispose(): void {
    rmSync(this.workingDirectory, { recursive: true, force: true });
  }

  public evaluate(entry: string): ReplEvaluation {
    const trimmed = entry.trim();

    if (trimmed === '') {
      return new ReplEvaluation([], '', false);
    }

    const asExpression = this.wrapAsExpression(trimmed);

    if (syntaxDiagnosticsOf(asExpression).length === 0) {
      return this.run(new ReplEntry(trimmed, asExpression, 1));
    }

    const statementDiagnostics = syntaxDiagnosticsOf(trimmed);

    if (statementDiagnostics.length === 0) {
      return this.run(new ReplEntry(trimmed, trimmed, 0));
    }

    if (
      statementDiagnostics.length > 0 &&
      statementDiagnostics.every((diagnostic) => canBeCompleted(diagnostic))
    ) {
      return new ReplEvaluation([], '', true);
    }

    const entryLine = this.executableLineCount() + 1;

    const firstDiagnostic = statementDiagnostics[0];

    return new ReplEvaluation(
      firstDiagnostic === undefined
        ? []
        : [this.formatDiagnostic(firstDiagnostic, trimmed, entryLine, 0)],
      '',
      false
    );
  }

  private wrapAsExpression(entry: string): string {
    const name = `__ray_repl_value_${this.wrapperCount}`;
    this.wrapperCount += 1;

    return [
      `local ${name} =`,
      entry,
      `if ${name} ~= null then`,
      `  print(${name})`,
      'end',
    ].join('\n');
  }

  private run(entry: ReplEntry): ReplEvaluation {
    const entryLine = this.executableLineCount() + 1;
    const program = [
      ...this.entries.map((item) => item.executable),
      entry.executable,
    ].join('\n');
    this.evaluationCount += 1;
    const result = this.compiler.run(
      program,
      join(this.workingDirectory, `evaluation-${this.evaluationCount}`)
    );

    if (result.build.compilation.hasErrors) {
      const relevant = result.build.compilation.diagnostics.filter(
        (diagnostic) => diagnostic.span.start.line >= entryLine
      );
      const chosen =
        relevant.length > 0 ? relevant : result.build.compilation.diagnostics;
      const messages = chosen.map((diagnostic) =>
        this.formatDiagnostic(
          diagnostic,
          entry.display,
          entryLine,
          entry.leadingLines
        )
      );

      return new ReplEvaluation(messages, '', false);
    }

    if (!result.build.succeeded) {
      return new ReplEvaluation([result.build.output.trimEnd()], '', false);
    }

    this.entries.push(entry);

    return this.collectOutput(result.standardOutput);
  }

  private collectOutput(standardOutput: string): ReplEvaluation {
    if (!standardOutput.startsWith(this.previousOutput)) {
      this.previousOutput = standardOutput;
      return new ReplEvaluation([], standardOutput, false);
    }

    const delta = standardOutput.slice(this.previousOutput.length);
    this.previousOutput = standardOutput;

    return new ReplEvaluation([], delta, false);
  }

  private executableLineCount(): number {
    return this.entries.reduce(
      (total, entry) => total + entry.executable.split('\n').length,
      0
    );
  }

  private formatDiagnostic(
    diagnostic: Diagnostic,
    entry: string,
    entryLine: number,
    leadingLines: number
  ): string {
    const line = Math.max(
      diagnostic.span.start.line - entryLine + 1 - leadingLines,
      1
    );
    const sourceLine = entry.split('\n')[line - 1] ?? '';
    const column = Math.max(diagnostic.span.start.column, 1);

    return [
      `<repl>:${line}:${column}: ${diagnostic.severity}: ${diagnostic.message}`,
      `  ${sourceLine}`,
      `  ${' '.repeat(column - 1)}^`,
    ].join('\n');
  }
}
