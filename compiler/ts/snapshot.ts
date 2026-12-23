// TSNS v1. The schema and the contract with examples/snapshot are in docs/frontend-snapshot.md.
export const NONE = 0xffffffff;
const HEADER = 40;
const FILE = 24;
const NODE = 36;
const SPEC = 16;
const DIAG = 24;

// tsrs_ast::Kind at the revision pinned in Cargo.toml.
const STRING = 10;
const TEMPLATE = 14;
const IDENTIFIER = 79;
const SOURCE_FILE = 308;
const KIND_COUNT = 352;

export interface SourceFile {
  path: number;
  source: number;
  root: number;
  nodeCount: number;
  firstSpecifier: number;
  specifierCount: number;
}

export interface SyntaxNode {
  file: number;
  kind: number;
  start: number;
  end: number;
  firstChild: number;
  childCount: number;
  text: number;
  type: number;
  symbol: number;
}

export interface Specifier {
  node: number;
  kind: "import" | "export" | "dynamic" | "require";
  loader: "import" | "require";
  text: string;
  json: boolean;
  textAttribute: boolean;
  probeSubpath: boolean;
  target: number;
}

export interface Diagnostic {
  file: number;
  start: number;
  end: number;
  category: number;
  code: number;
  message: number;
}

function check(ok: boolean, what: string): void {
  if (!ok) throw new RangeError("Invalid TSNS snapshot " + what);
}

function index(id: number, limit: number): void {
  check(Number.isInteger(id) && id >= 0 && id < limit, "index");
}

function span(start: number, end: number, size: number): void {
  check((start === NONE && end === NONE) || (start <= end && end <= size), "span");
}

// Own the bytes so validation remains true if the caller reuses the input buffer.
// Fixed-width records are read on demand. Decode each interned string exactly once.
export class Snapshot {
  readonly fileCount: number;
  readonly nodeCount: number;
  readonly specifierCount: number;
  readonly diagnosticCount: number;
  readonly typeCount: number;
  readonly symbolCount: number;
  readonly stringCount: number;
  readonly #view: DataView;
  readonly #nodes: number;
  readonly #specs: number;
  readonly #diags: number;
  readonly #types: number;
  readonly #offsets: number;
  readonly #strings: string[] = [];

  constructor(input: Uint8Array) {
    check(input.length >= HEADER && input.length < NONE, "length");
    const bytes = new Uint8Array(input);
    this.#view = new DataView(bytes.buffer);
    check(this.#word(0) === 0x534e5354, "magic");
    check(this.#word(4) === 1, "version");
    check(this.#word(8) === bytes.length, "size");
    this.fileCount = this.#word(12);
    this.nodeCount = this.#word(16);
    this.specifierCount = this.#word(20);
    this.diagnosticCount = this.#word(24);
    this.typeCount = this.#word(28);
    this.symbolCount = this.#word(32);
    this.stringCount = this.#word(36);
    // Keep arithmetic in JS numbers. Even all-u32::MAX counts sum to less than 2^53.
    this.#nodes = HEADER + this.fileCount * FILE;
    this.#specs = this.#nodes + this.nodeCount * NODE;
    this.#diags = this.#specs + this.specifierCount * SPEC;
    this.#types = this.#diags + this.diagnosticCount * DIAG;
    this.#offsets = this.#types + this.typeCount * 4;
    const pool = this.#offsets + (this.stringCount + 1) * 4;
    check(pool <= bytes.length && this.symbolCount <= this.nodeCount, "counts");
    check(this.#word(this.#offsets) === 0, "string origin");
    const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
    let start = pool;
    for (let i = 0; i < this.stringCount; i++) {
      const end = pool + this.#word(this.#offsets + 4 * (i + 1));
      check(end >= start && end <= bytes.length, "string range");
      this.#strings.push(decoder.decode(bytes.subarray(start, end)));
      start = end;
    }
    check(start === bytes.length, "trailing bytes");
    this.#validate();
  }

  #word(offset: number): number {
    return this.#view.getUint32(offset, true);
  }

  #byteLength(id: number): number {
    index(id, this.stringCount);
    const offset = this.#offsets + 4 * id;
    return this.#word(offset + 4) - this.#word(offset);
  }

  string(id: number): string {
    index(id, this.stringCount);
    return this.#strings[id];
  }

  file(id: number): SourceFile {
    index(id, this.fileCount);
    const p = HEADER + FILE * id;
    return {
      path: this.#word(p), source: this.#word(p + 4), root: this.#word(p + 8),
      nodeCount: this.#word(p + 12), firstSpecifier: this.#word(p + 16), specifierCount: this.#word(p + 20)
    };
  }

  node(id: number): SyntaxNode {
    index(id, this.nodeCount);
    const p = this.#nodes + NODE * id;
    return {
      file: this.#word(p), kind: this.#word(p + 4), start: this.#word(p + 8),
      end: this.#word(p + 12), firstChild: this.#word(p + 16), childCount: this.#word(p + 20),
      text: this.#word(p + 24), type: this.#word(p + 28), symbol: this.#word(p + 32)
    };
  }

  child(id: number, ordinal: number): number {
    const n = this.node(id);
    index(ordinal, n.childCount);
    return n.firstChild + ordinal;
  }

  specifier(id: number): Specifier {
    index(id, this.specifierCount);
    const p = this.#specs + SPEC * id;
    const node = this.#word(p);
    const kind = this.#word(p + 4);
    const attrs = this.#word(p + 8);
    const target = this.#word(p + 12);
    check(kind < 4 && attrs < 8 && (kind < 2 || attrs === 0), "specifier flags");
    if (target !== NONE) index(target, this.fileCount);
    const n = this.node(node);
    check(n.kind === STRING || n.kind === TEMPLATE, "specifier literal");
    return {
      node, kind: kind === 0 ? "import" : kind === 1 ? "export" : kind === 2 ? "dynamic" : "require",
      loader: kind === 3 ? "require" : "import", text: this.string(n.text),
      json: (attrs & 1) !== 0, textAttribute: (attrs & 2) !== 0, probeSubpath: (attrs & 4) !== 0, target
    };
  }

  specifiers(file: number): Specifier[] {
    const f = this.file(file);
    const result: Specifier[] = [];
    for (let i = 0; i < f.specifierCount; i++) result.push(this.specifier(f.firstSpecifier + i));
    return result;
  }

  diagnostic(id: number): Diagnostic {
    index(id, this.diagnosticCount);
    const p = this.#diags + DIAG * id;
    return {
      file: this.#word(p), start: this.#word(p + 4), end: this.#word(p + 8),
      category: this.#word(p + 12), code: this.#word(p + 16), message: this.#word(p + 20)
    };
  }

  typeLabel(id: number): number {
    index(id, this.typeCount);
    return this.#word(this.#types + 4 * id);
  }

  #validate(): void {
    let nextRoot = 0;
    let nextSpec = 0;
    let nextType = 0;
    let nextSymbol = 0;
    const paths = new Set<string>();
    for (let i = 0; i < this.fileCount; i++) {
      const f = this.file(i);
      const path = this.string(f.path);
      check(path.length > 0 && !paths.has(path), "file name");
      paths.add(path);
      const size = this.#byteLength(f.source);
      check(f.root === nextRoot && f.nodeCount > 0 && f.firstSpecifier === nextSpec, "file ranges");
      nextRoot += f.nodeCount;
      nextSpec += f.specifierCount;
      check(nextRoot <= this.nodeCount && nextSpec <= this.specifierCount, "file end");
      // Each queued child has a unique, strictly later index in this file. This
      // proves reachability and acyclicity without recursion or a visited bitmap.
      let nextChild = f.root + 1;
      for (let j = f.root; j < nextRoot; j++) {
        const n = this.node(j);
        check(n.file === i && n.kind < KIND_COUNT && (n.kind === SOURCE_FILE) === (j === f.root), "node");
        span(n.start, n.end, size);
        if (j === f.root) check(n.start === 0 && n.end === size, "source range");
        check(j < nextChild && n.firstChild === nextChild, "child range");
        nextChild += n.childCount;
        check(nextChild <= nextRoot, "child end");
        const hasText = (n.kind >= 8 && n.kind <= 10) || (n.kind >= 13 && n.kind <= 17)
          || n.kind === IDENTIFIER || n.kind === 80;
        if (hasText) index(n.text, this.stringCount);
        else check(n.text === NONE, "unexpected text");
        if (n.kind === IDENTIFIER) {
          index(n.type, this.typeCount);
          check(n.type <= nextType, "type order");
          if (n.type === nextType) nextType++;
          if (n.symbol !== NONE) {
            index(n.symbol, this.symbolCount);
            check(n.symbol <= nextSymbol, "symbol order");
            if (n.symbol === nextSymbol) nextSymbol++;
          }
        } else {
          check(n.type === NONE && n.symbol === NONE, "unexpected type or symbol");
        }
      }
      check(nextChild === nextRoot, "unreachable nodes");
      for (let j = f.firstSpecifier; j < nextSpec; j++) {
        const s = this.specifier(j);
        check(s.node >= f.root && s.node < nextRoot, "specifier owner");
      }
    }
    check(nextRoot === this.nodeCount && nextSpec === this.specifierCount, "unused records");
    check(nextType === this.typeCount && nextSymbol === this.symbolCount, "unused IDs");
    for (let i = 0; i < this.typeCount; i++) index(this.typeLabel(i), this.stringCount);
    for (let i = 0; i < this.diagnosticCount; i++) {
      const d = this.diagnostic(i);
      const size = d.file === NONE ? NONE - 1 : this.#byteLength(this.file(d.file).source);
      span(d.start, d.end, size);
      check(d.category < 4 && d.code > 0 && d.code <= 0x7fffffff, "diagnostic");
      index(d.message, this.stringCount);
    }
  }
}

export function readSnapshot(bytes: Uint8Array): Snapshot {
  return new Snapshot(bytes);
}
