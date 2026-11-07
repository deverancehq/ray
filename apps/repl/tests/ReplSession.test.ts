import { afterAll, describe, expect, it } from 'vitest';

import { ReplSession } from '../source/ReplSession.js';

const sessions: ReplSession[] = [];

const createSession = (): ReplSession => {
  const session = new ReplSession();
  sessions.push(session);
  return session;
};

afterAll(() => {
  sessions.forEach((session) => session.dispose());
});

describe('ReplSession expressions', () => {
  it('evaluates and prints a bare expression', () => {
    const session = createSession();

    expect(session.evaluate('1 + 2').output).toBe('3\n');
  });

  it('prints string expressions', () => {
    const session = createSession();

    expect(session.evaluate('"hello"').output).toBe('hello\n');
  });

  it('does not double print a call statement', () => {
    const session = createSession();

    expect(session.evaluate('print("one")').output).toBe('one\n');
  });

  it('keeps declarations silent', () => {
    const session = createSession();
    const evaluation = session.evaluate('local value = 5');

    expect(evaluation.output).toBe('');
    expect(evaluation.hasErrors).toBe(false);
  });
});

describe('ReplSession state', () => {
  it('keeps locals between inputs', () => {
    const session = createSession();
    session.evaluate('local value = 5');

    expect(session.evaluate('value * 2').output).toBe('10\n');
  });

  it('keeps reassignments between inputs', () => {
    const session = createSession();
    session.evaluate('local value = 5');
    session.evaluate('value = 7');

    expect(session.evaluate('value').output).toBe('7\n');
  });

  it('does not repeat previous output', () => {
    const session = createSession();
    session.evaluate('print("first")');

    expect(session.evaluate('print("second")').output).toBe('second\n');
  });

  it('keeps function definitions between inputs', () => {
    const session = createSession();
    session.evaluate(
      'local function double(value: number): number return value * 2 end'
    );

    expect(session.evaluate('double(21)').output).toBe('42\n');
  });

  it('reports the accumulated source', () => {
    const session = createSession();
    session.evaluate('local value = 1');
    session.evaluate('value += 1');

    expect(session.source).toBe('local value = 1\nvalue += 1');
    expect(session.history).toHaveLength(2);
  });

  it('forgets everything after a reset', () => {
    const session = createSession();
    session.evaluate('local value = 1');
    session.reset();

    expect(session.source).toBe('');
    expect(session.evaluate('value').diagnostics.join('\n')).toContain(
      "Unknown name 'value'"
    );
  });
});

describe('ReplSession multi line input', () => {
  it('asks for more input on an unfinished block', () => {
    const session = createSession();

    expect(session.evaluate('if true then').needsMoreInput).toBe(true);
  });

  it('asks for more input on an unfinished table', () => {
    const session = createSession();

    expect(session.evaluate('local point = {').needsMoreInput).toBe(true);
  });

  it('reports an unterminated interpolation instead of asking for input', () => {
    const session = createSession();
    const evaluation = session.evaluate('print(`run {index`)');

    expect(evaluation.needsMoreInput).toBe(false);
    expect(evaluation.diagnostics.join('\n')).toContain('Unterminated');
  });

  it('reports an unterminated string instead of asking for input', () => {
    const session = createSession();
    const evaluation = session.evaluate('print("hello)');

    expect(evaluation.needsMoreInput).toBe(false);
    expect(evaluation.hasErrors).toBe(true);
  });

  it('evaluates a multi line block', () => {
    const session = createSession();
    const entry = 'if true then\n  print("inside")\nend';

    expect(session.evaluate(entry).output).toBe('inside\n');
  });

  it('evaluates a multi line function', () => {
    const session = createSession();

    session.evaluate(
      'local function add(left: number, right: number): number\n  return left + right\nend'
    );

    expect(session.evaluate('add(2, 3)').output).toBe('5\n');
  });
});

describe('ReplSession diagnostics', () => {
  it('reports a syntax error without adding the entry', () => {
    const session = createSession();
    const evaluation = session.evaluate('local = 5');

    expect(evaluation.hasErrors).toBe(true);
    expect(session.source).toBe('');
  });

  it('reports a type error', () => {
    const session = createSession();
    const evaluation = session.evaluate('local value: number = "text"');

    expect(evaluation.hasErrors).toBe(true);
    expect(evaluation.diagnostics.join('\n')).toContain('Cannot assign string');
  });

  it('reports an unknown name', () => {
    const session = createSession();
    const evaluation = session.evaluate('missing + 1');

    expect(evaluation.diagnostics.join('\n')).toContain(
      "Unknown name 'missing'"
    );
  });

  it('points at the current entry line numbers', () => {
    const session = createSession();
    session.evaluate('local value = 1');
    const evaluation = session.evaluate('local other: number = "text"');

    expect(evaluation.diagnostics.join('\n')).toContain('<repl>:1:');
  });

  it('recovers after an error', () => {
    const session = createSession();
    session.evaluate('local value: number = "text"');
    session.evaluate('local other = 2');

    expect(session.evaluate('other').output).toBe('2\n');
  });
});
