export class SourcePosition {
  constructor(
    public readonly offset: number,
    public readonly line: number,
    public readonly column: number
  ) {}
}
