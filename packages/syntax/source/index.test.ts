import { describe, expect, it } from 'vitest';
import { version } from './index.js';

describe('@ray/syntax', () => {
  it('exports the package version', () => {
    expect(version).toBe('1.0.0');
  });
});
