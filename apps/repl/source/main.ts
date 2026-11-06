import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline/promises';

import { Compiler } from '@ray/compiler';

const compiler = new Compiler();
const workingDirectory = mkdtempSync(join(tmpdir(), 'ray-repl-'));
const reader = createInterface({
  input: process.stdin,
  output: process.stdout,
});

const binaryPath = join(workingDirectory, 'repl');

const evaluate = (source: string): void => {
  const result = compiler.run(source, binaryPath);

  if (result.build.compilation.hasErrors) {
    process.stdout.write(
      `${result.build.compilation.formatDiagnostics('<repl>')}\n`
    );
    return;
  }

  if (!result.build.succeeded) {
    process.stdout.write(`${result.build.output}\n`);
    return;
  }

  process.stdout.write(result.standardOutput);

  if (result.standardError !== '') {
    process.stderr.write(result.standardError);
  }
};

const main = async (): Promise<void> => {
  process.stdout.write('Ray 1.0.0-beta.1\n');
  process.stdout.write(
    "Each line is compiled and executed on its own. Type ':quit' to exit.\n"
  );

  while (true) {
    const line = await reader.question('ray> ').catch(() => null);

    if (line === null || line.trim() === ':quit') {
      break;
    }

    if (line.trim() === '') {
      continue;
    }

    evaluate(line);
  }

  reader.close();
  rmSync(workingDirectory, { recursive: true, force: true });
};

void main();
