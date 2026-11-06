import { SourceSpan } from '@ray/syntax';

import type { Statement } from './Statement.js';

export class Block {
  public readonly kind = 'Block';

  constructor(
    public readonly statements: readonly Statement[],
    public readonly span: SourceSpan
  ) {}
}
