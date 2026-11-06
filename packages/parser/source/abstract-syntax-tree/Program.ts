import { SourceSpan } from '@ray/syntax';

import type { Block } from './Block.js';

export class Program {
  public readonly kind = 'Program';

  constructor(
    public readonly body: Block,
    public readonly span: SourceSpan
  ) {}
}
