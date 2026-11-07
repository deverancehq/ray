import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterAll, describe, expect, it } from 'vitest';

import { Compiler } from '../source/Compiler.js';

const projectsRoot = mkdtempSync(join(tmpdir(), 'ray-modules-'));

afterAll(() => {
  rmSync(projectsRoot, { recursive: true, force: true });
});

const createProject = (files: Record<string, string>): string => {
  const directory = mkdtempSync(join(projectsRoot, 'project-'));
  const created: string[] = [];

  for (const [name, contents] of Object.entries(files)) {
    const path = join(directory, name);
    writeFileSync(path, contents);
    created.push(path);
  }

  return join(directory, 'main.ray');
};

const runProject = (files: Record<string, string>) => {
  const entryPath = createProject(files);

  return new Compiler().runProject(
    entryPath,
    join(projectsRoot, `binary-${Date.now()}-${Math.random()}`)
  );
};

describe('Modules', () => {
  it('imports an exported function', () => {
    const result = runProject({
      'main.ray': 'import { double } from "./math.ray"\nprint(double(21))',
      'math.ray':
        'export function double(value: number): number return value * 2 end',
    });

    expect(result.build.compilation.formatDiagnostics()).toBe('');
    expect(result.standardOutput.trimEnd()).toBe('42');
  });

  it('imports an exported constant', () => {
    const result = runProject({
      'main.ray': 'import { answer } from "./answers.ray"\nprint(answer)',
      'answers.ray': 'export const answer = 42',
    });

    expect(result.standardOutput.trimEnd()).toBe('42');
  });

  it('keeps exported functions typed', () => {
    const result = runProject({
      'main.ray': 'import { double } from "./math.ray"\nprint(double("text"))',
      'math.ray':
        'export function double(value: number): number return value * 2 end',
    });

    expect(result.build.compilation.hasErrors).toBe(true);
    expect(result.build.compilation.formatDiagnostics()).toContain(
      'Cannot assign string'
    );
  });

  it('runs module level code once', () => {
    const result = runProject({
      'main.ray':
        'import { total } from "./state.ray"\nimport { total as again } from "./state.ray"\nprint(total)\nprint(again)',
      'state.ray': 'print("loading")\nexport const total = 3',
    });

    expect(result.standardOutput.trimEnd()).toBe('loading\n3\n3');
  });

  it('resolves transitive dependencies in order', () => {
    const result = runProject({
      'main.ray': 'import { value } from "./first.ray"\nprint(value)',
      'first.ray':
        'import { base } from "./second.ray"\nexport const value = base + 1',
      'second.ray': 'export const base = 6',
    });

    expect(result.standardOutput.trimEnd()).toBe('7');
  });

  it('shares closures across modules', () => {
    const result = runProject({
      'main.ray':
        'import { makeCounter } from "./counter.ray"\nlocal counter = makeCounter()\ncounter()\ncounter()\nprint(counter())',
      'counter.ray':
        'export function makeCounter(): () -> number\n  local count = 0\n  return function(): number count += 1 return count end\nend',
    });

    expect(result.standardOutput.trimEnd()).toBe('3');
  });

  it('reports a missing export', () => {
    const result = runProject({
      'main.ray': 'import { missing } from "./math.ray"\nprint(missing)',
      'math.ray':
        'export function double(value: number): number return value * 2 end',
    });

    expect(result.build.compilation.hasErrors).toBe(true);
    expect(result.build.compilation.formatDiagnostics()).toContain(
      "does not export 'missing'"
    );
  });

  it('reports a missing module', () => {
    const result = runProject({
      'main.ray': 'import { value } from "./nowhere.ray"\nprint(value)',
    });

    expect(result.build.compilation.hasErrors).toBe(true);
    expect(result.build.compilation.formatDiagnostics()).toContain(
      'Cannot find module'
    );
  });

  it('reports circular imports', () => {
    const result = runProject({
      'main.ray': 'import { value } from "./first.ray"\nprint(value)',
      'first.ray':
        'import { other } from "./second.ray"\nexport const value = 1',
      'second.ray':
        'import { value } from "./first.ray"\nexport const other = 2',
    });

    expect(result.build.compilation.hasErrors).toBe(true);
    expect(result.build.compilation.formatDiagnostics()).toContain(
      'Circular module import'
    );
  });

  it('rejects exporting a mutable local', () => {
    const result = runProject({
      'main.ray': 'import { value } from "./bad.ray"\nprint(value)',
      'bad.ray': 'export local value = 1',
    });

    expect(result.build.compilation.hasErrors).toBe(true);
    expect(result.build.compilation.formatDiagnostics()).toContain(
      "Only 'const' and 'function' declarations can be exported"
    );
  });

  it('resolves a module path without an extension', () => {
    const result = runProject({
      'main.ray': 'import { value } from "./lib"\nprint(value)',
      'lib.ray': 'export const value = 9',
    });

    expect(result.standardOutput.trimEnd()).toBe('9');
  });
});
