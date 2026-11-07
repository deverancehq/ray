import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vitest/config';

const sourceEntry = (path: string): string =>
  fileURLToPath(new URL(path, import.meta.url));

export default defineConfig({
  test: {
    environment: 'node',
    include: ['packages/*/tests/**/*.test.ts', 'apps/*/tests/**/*.test.ts'],
  },
  resolve: {
    alias: {
      '@ray/syntax': sourceEntry('./packages/syntax/source/index.ts'),
      '@ray/lexer': sourceEntry('./packages/lexer/source/index.ts'),
      '@ray/parser': sourceEntry('./packages/parser/source/index.ts'),
      '@ray/validator': sourceEntry('./packages/validator/source/index.ts'),
      '@ray/generator': sourceEntry('./packages/generator/source/index.ts'),
      '@ray/compiler': sourceEntry('./packages/compiler/source/index.ts'),
    },
  },
});
