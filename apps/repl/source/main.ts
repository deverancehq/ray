import { readFileSync } from 'node:fs';
import { createInterface } from 'node:readline/promises';

import { ReplEvaluation, ReplSession } from './ReplSession.js';

const session = new ReplSession();
const reader = createInterface({
  input: process.stdin,
  output: process.stdout,
});

const commands = new Map<string, string>([
  [':help', 'Show this help.'],
  [':quit', 'Leave the prompt.'],
  [':reset', 'Forget every declaration in this session.'],
  [':list', 'Print the accumulated session source.'],
]);

const printBanner = (): void => {
  process.stdout.write('Ray 1.0.0-beta.1\n');
  process.stdout.write(
    "Type Ray code, or ':help' for the available commands.\n\n"
  );
};

const printHelp = (): void => {
  for (const [name, description] of commands) {
    process.stdout.write(`  ${name.padEnd(9)} ${description}\n`);
  }

  process.stdout.write('\n');
};

const printEvaluation = (evaluation: ReplEvaluation): void => {
  for (const message of evaluation.diagnostics) {
    process.stdout.write(`${message}\n`);
  }

  if (evaluation.output !== '') {
    process.stdout.write(evaluation.output);
  }
};

const handleCommand = (command: string): boolean => {
  switch (command) {
    case ':help':
      printHelp();
      return true;
    case ':quit':
    case ':q':
      return false;
    case ':reset':
      session.reset();
      process.stdout.write('Session cleared.\n');
      return true;
    case ':list':
      process.stdout.write(
        `${session.source === '' ? '(empty)' : session.source}\n`
      );
      return true;
    default:
      process.stdout.write(`Unknown command '${command}'. Type ':help'.\n`);
      return true;
  }
};

const runScript = (script: string): void => {
  const lines = script.split('\n');
  let index = 0;

  while (index < lines.length) {
    const line = lines[index] ?? '';
    index += 1;
    const trimmed = line.trim();

    if (trimmed === '') {
      continue;
    }

    if (trimmed.startsWith(':')) {
      if (!handleCommand(trimmed)) {
        return;
      }

      continue;
    }

    let entry = line;
    let evaluation = session.evaluate(entry);

    while (evaluation.needsMoreInput && index < lines.length) {
      entry += `\n${lines[index] ?? ''}`;
      index += 1;
      evaluation = session.evaluate(entry);
    }

    if (evaluation.needsMoreInput) {
      process.stdout.write('<repl>:1:1: error: Unexpected end of input.\n');
      continue;
    }

    printEvaluation(evaluation);
  }
};

const main = async (): Promise<void> => {
  if (!process.stdin.isTTY) {
    runScript(readFileSync(0, 'utf8'));
    session.dispose();
    return;
  }

  printBanner();
  let running = true;

  while (running) {
    const firstLine = await reader.question('ray> ').catch(() => null);

    if (firstLine === null) {
      break;
    }

    const trimmed = firstLine.trim();

    if (trimmed === '') {
      continue;
    }

    if (trimmed.startsWith(':')) {
      running = handleCommand(trimmed);
      continue;
    }

    let entry = firstLine;
    let evaluation = session.evaluate(entry);

    while (evaluation.needsMoreInput) {
      const continuation = await reader.question('  ... ').catch(() => null);

      if (continuation === null) {
        running = false;
        break;
      }

      entry += `\n${continuation}`;
      evaluation = session.evaluate(entry);
    }

    if (evaluation.needsMoreInput && running) {
      process.stdout.write('Unexpected end of input.\n');
    } else if (running) {
      printEvaluation(evaluation);
    }
  }

  reader.close();
  session.dispose();
  process.stdout.write('\n');
};

void main();
