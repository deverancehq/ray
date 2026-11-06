import { spawnSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';

import { LlvmGenerator } from '@ray/generator';
import { Parser as RayParser } from '@ray/parser';
import { Diagnostic, Lexer } from '@ray/syntax';
import { Validator } from '@ray/validator';

const require = createRequire(import.meta.url);

export class CompilerOptions {
  constructor(
    public readonly targetTriple: string | null = null,
    public readonly compilerPath: string = 'clang',
    public readonly optimizationLevel: string = '-O1'
  ) {}
}

export class CompilationResult {
  constructor(
    public readonly diagnostics: readonly Diagnostic[],
    public readonly intermediateRepresentation: string | null
  ) {}

  public get hasErrors(): boolean {
    return this.diagnostics.some(
      (diagnostic) => diagnostic.severity === 'error'
    );
  }

  public formatDiagnostics(fileName = '<source>'): string {
    return this.diagnostics
      .map((diagnostic) => diagnostic.format(fileName))
      .join('\n');
  }
}

export class BuildResult {
  constructor(
    public readonly compilation: CompilationResult,
    public readonly binaryPath: string | null,
    public readonly output: string
  ) {}

  public get succeeded(): boolean {
    return this.binaryPath !== null && !this.compilation.hasErrors;
  }
}

export class RunResult {
  constructor(
    public readonly build: BuildResult,
    public readonly standardOutput: string,
    public readonly standardError: string,
    public readonly status: number | null
  ) {}

  public get succeeded(): boolean {
    return this.build.succeeded && this.status === 0;
  }
}

export class Compiler {
  public constructor(
    public readonly options: CompilerOptions = new CompilerOptions()
  ) {}

  public compile(source: string): CompilationResult {
    const lexerResult = new Lexer(source).tokenize();
    const parserResult = new RayParser(lexerResult.tokens).parseProgram();
    const validatorResult = new Validator().validate(parserResult.program);
    const diagnostics = [
      ...lexerResult.diagnostics,
      ...parserResult.diagnostics,
      ...validatorResult.diagnostics,
    ];
    const hasErrors = diagnostics.some(
      (diagnostic) => diagnostic.severity === 'error'
    );

    if (hasErrors) {
      return new CompilationResult(diagnostics, null);
    }

    const intermediateRepresentation = new LlvmGenerator(
      validatorResult
    ).generate();

    return new CompilationResult(diagnostics, intermediateRepresentation);
  }

  public build(source: string, outputPath: string): BuildResult {
    const compilation = this.compile(source);

    if (compilation.intermediateRepresentation === null) {
      return new BuildResult(compilation, null, '');
    }

    const intermediatePath = `${outputPath}.ll`;
    const runtimeSource = join(this.runtimeRoot(), 'source', 'ray_runtime.c');
    const runtimeInclude = join(this.runtimeRoot(), 'include');

    writeFileSync(intermediatePath, compilation.intermediateRepresentation);

    const argumentsList = [
      intermediatePath,
      runtimeSource,
      '-I',
      runtimeInclude,
      this.options.optimizationLevel,
      '-o',
      outputPath,
    ];

    if (this.options.targetTriple !== null) {
      argumentsList.push('-target', this.options.targetTriple);
    }

    const process = spawnSync(this.options.compilerPath, argumentsList, {
      encoding: 'utf8',
    });
    const output = `${process.stdout ?? ''}${process.stderr ?? ''}`;
    const succeeded = process.status === 0;

    return new BuildResult(compilation, succeeded ? outputPath : null, output);
  }

  public run(source: string, outputPath: string): RunResult {
    const build = this.build(source, outputPath);

    if (!build.succeeded || build.binaryPath === null) {
      return new RunResult(build, '', build.output, null);
    }

    const execution = spawnSync(build.binaryPath, [], { encoding: 'utf8' });

    return new RunResult(
      build,
      execution.stdout ?? '',
      execution.stderr ?? '',
      execution.status
    );
  }

  private runtimeRoot(): string {
    return dirname(require.resolve('@ray/runtime/package.json'));
  }
}
