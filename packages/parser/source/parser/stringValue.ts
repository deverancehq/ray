const simpleEscapes = new Map<string, string>([
  ['a', '\u0007'],
  ['b', '\b'],
  ['f', '\f'],
  ['n', '\n'],
  ['r', '\r'],
  ['t', '\t'],
  ['v', '\v'],
  ['\\', '\\'],
  ['"', '"'],
  ["'", "'"],
  ['\n', '\n'],
]);

const countLongBracketLevel = (lexeme: string): number => {
  const opening = /^\[(=*)\[/.exec(lexeme);
  return opening?.[1]?.length ?? -1;
};

export const stringValueOf = (lexeme: string): string => {
  const level = countLongBracketLevel(lexeme);

  if (level >= 0) {
    const openingLength = level + 2;
    const content = lexeme.slice(openingLength, lexeme.length - openingLength);

    if (content.startsWith('\r\n')) {
      return content.slice(2);
    }

    return content.startsWith('\n') ? content.slice(1) : content;
  }

  return decodeQuotedBody(lexeme.slice(1, -1));
};

export const decodeInterpolatedText = (text: string): string =>
  decodeQuotedBody(text);

const decodeQuotedBody = (body: string): string => {
  let result = '';
  let index = 0;

  while (index < body.length) {
    const character = body[index] ?? '';

    if (character !== '\\') {
      result += character;
      index += 1;
      continue;
    }

    const escape = body[index + 1] ?? '';

    if (escape === 'z') {
      index += 2;

      while (index < body.length && /\s/.test(body[index] ?? '')) {
        index += 1;
      }

      continue;
    }

    if (escape === 'x') {
      result += String.fromCharCode(
        Number.parseInt(body.slice(index + 2, index + 4), 16)
      );
      index += 4;
      continue;
    }

    if (escape === 'u') {
      const closing = body.indexOf('}', index);
      const hexadecimal = body.slice(index + 3, closing);
      result += String.fromCodePoint(Number.parseInt(hexadecimal, 16));
      index = closing + 1;
      continue;
    }

    if (/[0-9]/.test(escape)) {
      const digits = /^[0-9]{1,3}/.exec(body.slice(index + 1))?.[0] ?? '0';
      result += String.fromCharCode(Number.parseInt(digits, 10));
      index += digits.length + 1;
      continue;
    }

    const simple = simpleEscapes.get(escape);

    if (simple !== undefined) {
      result += simple;
      index += 2;
      continue;
    }

    result += escape;
    index += 2;
  }

  return result;
};
