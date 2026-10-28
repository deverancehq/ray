import { describe, it, expect } from 'vitest';
import { version } from './index.js';

describe('@ray/syntax', () => {
  it('should have a version', () => {
    expect(version).toBe('1.0.0');
  });
});
