import { SourcePosition } from './SourcePosition.js';

export class SourceSpan {
  constructor(
    public readonly start: SourcePosition,
    public readonly end: SourcePosition
  ) {}

  public get length(): number {
    return this.end.offset - this.start.offset;
  }
}
