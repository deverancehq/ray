class IrBlock {
  public readonly lines: string[] = [];
  public terminated = false;

  constructor(public readonly label: string) {}
}

export class IrFunction {
  private readonly blocks = new Map<string, IrBlock>();
  private readonly prologueLines: string[] = [];
  private currentBlock: IrBlock;
  private temporaryIndex = 0;
  private labelIndex = 0;
  private prologueIndex = 0;

  constructor(
    public readonly name: string,
    public readonly returnType: string | null,
    public readonly parameters: readonly string[]
  ) {
    this.currentBlock = this.createBlock('entry');
  }

  public get terminated(): boolean {
    return this.currentBlock.terminated;
  }

  public get currentLabel(): string {
    return this.currentBlock.label;
  }

  public prologueValue(prefix: string): string {
    const name = `%${prefix}${this.prologueIndex}`;
    this.prologueIndex += 1;
    return name;
  }

  public emitPrologue(line: string): void {
    this.prologueLines.push(`  ${line}`);
  }

  public emit(line: string): void {
    if (this.currentBlock.terminated) {
      throw new Error(
        `Cannot emit '${line}' after the block '${this.currentBlock.label}' ended.`
      );
    }

    this.currentBlock.lines.push(`  ${line}`);
  }

  public value(prefix = 'temporary'): string {
    const name = `%${prefix}${this.temporaryIndex}`;
    this.temporaryIndex += 1;
    return name;
  }

  public label(prefix: string): string {
    const name = `${prefix}.${this.labelIndex}`;
    this.labelIndex += 1;
    return name;
  }

  public beginBlock(label: string): void {
    const existing = this.blocks.get(label);

    if (existing !== undefined) {
      this.currentBlock = existing;
      return;
    }

    this.currentBlock = this.createBlock(label);
  }

  public branch(label: string): void {
    this.emit(`br label %${label}`);
    this.currentBlock.terminated = true;
  }

  public conditionalBranch(
    condition: string,
    whenTrue: string,
    whenFalse: string
  ): void {
    this.emit(`br i1 ${condition}, label %${whenTrue}, label %${whenFalse}`);
    this.currentBlock.terminated = true;
  }

  public returnValue(value: string | null): void {
    if (this.returnType === null) {
      this.emit('ret void');
    } else if (value === null) {
      this.emit(`ret ${this.returnType} zeroinitializer`);
    } else {
      this.emit(`ret ${this.returnType} ${value}`);
    }

    this.currentBlock.terminated = true;
  }

  public render(): string {
    const parameterList = this.parameters.join(', ');
    const header =
      this.returnType === null
        ? `define void @${this.name}(${parameterList}) {`
        : `define ${this.returnType} @${this.name}(${parameterList}) {`;
    const body: string[] = [];

    for (const block of this.blocks.values()) {
      body.push(`${block.label}:`);

      if (block.label === 'entry') {
        body.push(...this.prologueLines);
      }

      body.push(...block.lines);
    }

    return [header, ...body, '}', ''].join('\n');
  }

  private createBlock(label: string): IrBlock {
    const block = new IrBlock(label);
    this.blocks.set(label, block);
    return block;
  }
}

export class IrModule {
  private readonly globals: string[] = [];
  private readonly declarations: string[] = [];
  private readonly functions: IrFunction[] = [];
  private stringIndex = 0;

  public declare(signature: string): void {
    const declaration = `declare ${signature}`;

    if (!this.declarations.includes(declaration)) {
      this.declarations.push(declaration);
    }
  }

  public addGlobal(declaration: string): void {
    this.globals.push(declaration);
  }

  public stringConstant(value: string): string {
    const pointer = `@.string.${this.stringIndex}`;
    this.stringIndex += 1;

    const bytes = [...Buffer.from(value, 'utf8')].map((byte) => {
      if (byte >= 0x20 && byte <= 0x7e && byte !== 0x22 && byte !== 0x5c) {
        return String.fromCharCode(byte);
      }

      return `\\${byte.toString(16).toUpperCase().padStart(2, '0')}`;
    });

    const length = Buffer.byteLength(value, 'utf8');
    this.globals.push(
      `${pointer} = private unnamed_addr constant [${length + 1} x i8] c"${bytes.join('')}\\00", align 1`
    );

    return pointer;
  }

  public addFunction(fn: IrFunction): void {
    this.functions.push(fn);
  }

  public render(): string {
    const sections = [
      '%RayValue = type { i64, i64 }',
      '',
      ...this.globals,
      '',
      ...this.declarations,
      '',
      ...this.functions.map((fn) => fn.render()),
    ];

    return sections.join('\n');
  }
}
