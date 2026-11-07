import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';

import { LlvmGenerator, ModuleImportBinding, ModuleUnit } from '@ray/generator';
import { ImportStatement, Parser as RayParser, Program } from '@ray/parser';
import { Lexer } from '@ray/lexer';
import {
  Diagnostic,
  DiagnosticBag,
  SourcePosition,
  SourceSpan,
} from '@ray/syntax';
import { RayType, Validator } from '@ray/validator';

const require = createRequire(import.meta.url);

const syntheticSpan = new SourceSpan(
  new SourcePosition(0, 0, 0),
  new SourcePosition(0, 0, 0)
);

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

class LoadedModule {
  public exports: ReadonlyMap<string, RayType> = new Map();

  constructor(
    public readonly path: string,
    public readonly identifier: string,
    public readonly program: Program,
    public readonly imports: readonly ImportStatement[],
    public readonly diagnostics: readonly Diagnostic[],
    public readonly isEntryPoint: boolean
  ) {}
}

export class Compiler {
  public constructor(
    public readonly options: CompilerOptions = new CompilerOptions()
  ) {}

  public compile(source: string): CompilationResult {
    const loaded = this.loadSource(source);

    return this.generate([loaded]);
  }

  public compileProject(entryPath: string): CompilationResult {
    const absoluteEntry = resolve(entryPath);
    const loadDiagnostics = new DiagnosticBag();
    const modules = this.loadProject(absoluteEntry, loadDiagnostics);
    const result = this.generate(modules);
    const diagnostics = [...loadDiagnostics.diagnostics, ...result.diagnostics];
    const hasErrors = diagnostics.some(
      (diagnostic) => diagnostic.severity === 'error'
    );

    return new CompilationResult(
      diagnostics,
      hasErrors ? null : result.intermediateRepresentation
    );
  }

  public build(source: string, outputPath: string): BuildResult {
    return this.link(this.compile(source), outputPath);
  }

  public buildProject(entryPath: string, outputPath: string): BuildResult {
    return this.link(this.compileProject(entryPath), outputPath);
  }

  public run(source: string, outputPath: string): RunResult {
    return this.execute(this.build(source, outputPath));
  }

  public runProject(entryPath: string, outputPath: string): RunResult {
    return this.execute(this.buildProject(entryPath, outputPath));
  }

  private loadSource(source: string): LoadedModule {
    const lexerResult = new Lexer(source).tokenize();
    const parserResult = new RayParser(lexerResult.tokens).parseProgram();
    const diagnostics = [
      ...lexerResult.diagnostics,
      ...parserResult.diagnostics,
    ];
    const imports = parserResult.program.body.statements.filter(
      (statement): statement is ImportStatement =>
        statement.kind === 'ImportStatement'
    );

    return new LoadedModule(
      '<source>',
      'module0',
      parserResult.program,
      imports,
      diagnostics,
      true
    );
  }

  private loadProject(
    entryPath: string,
    diagnostics: DiagnosticBag
  ): LoadedModule[] {
    const loadedModules = new Map<string, LoadedModule>();
    const orderedModules: LoadedModule[] = [];
    const visiting = new Set<string>();

    const visit = (path: string, isEntryPoint: boolean): void => {
      if (visiting.has(path)) {
        diagnostics.error('Circular module import detected.', syntheticSpan);
        return;
      }

      if (loadedModules.has(path)) {
        return;
      }

      if (!existsSync(path)) {
        diagnostics.error(`Cannot find module '${path}'.`, syntheticSpan);
        return;
      }

      visiting.add(path);
      const source = readFileSync(path, 'utf8');
      const lexerResult = new Lexer(source).tokenize();
      const parserResult = new RayParser(lexerResult.tokens).parseProgram();
      const imports = parserResult.program.body.statements.filter(
        (statement): statement is ImportStatement =>
          statement.kind === 'ImportStatement'
      );
      const module = new LoadedModule(
        path,
        `module${loadedModules.size}`,
        parserResult.program,
        imports,
        [...lexerResult.diagnostics, ...parserResult.diagnostics],
        isEntryPoint
      );

      loadedModules.set(path, module);

      for (const importStatement of imports) {
        visit(this.resolveModulePath(path, importStatement.modulePath), false);
      }

      visiting.delete(path);
      orderedModules.push(module);
    };

    visit(entryPath, true);

    return orderedModules;
  }

  private resolveModulePath(fromPath: string, specifier: string): string {
    const candidate = resolve(dirname(fromPath), specifier);

    return existsSync(candidate) ? candidate : `${candidate}.ray`;
  }

  private generate(modules: readonly LoadedModule[]): CompilationResult {
    const diagnostics: Diagnostic[] = [];

    for (const module of modules) {
      diagnostics.push(...module.diagnostics);
    }

    if (diagnostics.some((diagnostic) => diagnostic.severity === 'error')) {
      return new CompilationResult(diagnostics, null);
    }

    const modulesByPath = new Map<string, LoadedModule>();
    const units: ModuleUnit[] = [];

    for (const module of modules) {
      modulesByPath.set(module.path, module);
      const importedSymbols = new Map<string, RayType>();
      const bindings: ModuleImportBinding[] = [];

      for (const importStatement of module.imports) {
        const dependencyPath = this.resolveModulePath(
          module.path,
          importStatement.modulePath
        );
        const dependency = modulesByPath.get(dependencyPath);

        if (dependency === undefined) {
          continue;
        }

        for (const binding of importStatement.bindings) {
          const type = dependency.exports.get(binding.exportName);

          if (type === undefined) {
            diagnostics.push(
              new Diagnostic(
                'error',
                `Module '${importStatement.modulePath}' does not export '${binding.exportName}'.`,
                importStatement.span
              )
            );
            continue;
          }

          importedSymbols.set(binding.localName, type);
          bindings.push(
            new ModuleImportBinding(
              binding.localName,
              dependency.identifier,
              binding.exportName
            )
          );
        }
      }

      const validatorResult = new Validator().validate(
        module.program,
        importedSymbols
      );

      diagnostics.push(...validatorResult.diagnostics);
      module.exports = validatorResult.exports;
      units.push(
        new ModuleUnit(
          module.identifier,
          validatorResult,
          bindings,
          module.isEntryPoint
        )
      );
    }

    if (diagnostics.some((diagnostic) => diagnostic.severity === 'error')) {
      return new CompilationResult(diagnostics, null);
    }

    return new CompilationResult(
      diagnostics,
      new LlvmGenerator(units).generate()
    );
  }

  private link(
    compilation: CompilationResult,
    outputPath: string
  ): BuildResult {
    if (compilation.intermediateRepresentation === null) {
      return new BuildResult(compilation, null, '');
    }

    const intermediatePath = `${outputPath}.ll`;
    const runtimeSource = resolve(
      this.runtimeRoot(),
      'source',
      'ray_runtime.c'
    );
    const runtimeInclude = resolve(this.runtimeRoot(), 'include');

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

    return new BuildResult(
      compilation,
      process.status === 0 ? outputPath : null,
      output
    );
  }

  private execute(build: BuildResult): RunResult {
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
