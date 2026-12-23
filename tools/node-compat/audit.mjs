// Run from any directory. Only Node's builtins execute. Parse tsn sources as data.
import { readFileSync, writeFileSync, existsSync, readdirSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { builtinModules } from 'node:module';
import { fileURLToPath } from 'node:url';
import ts from 'typescript';
import { syncRegistry } from './registry.mjs';

const root = fileURLToPath(new URL('../../', import.meta.url));
const dir = root + 'lib/node/';
const baseline = root + 'tools/node-compat/gaps.tsv';
const mode = process.argv[2] ?? '--check';
if (!['--check', '--write', '--list'].includes(mode)) throw Error('Use --check, --write or --list');
if (mode !== '--list' && (process.version !== 'v24.22.2' || process.platform !== 'linux' || process.arch !== 'x64'))
  throw Error('Use Linux x64 Node v24.22.2 for reproducible snapshots, or --list to inspect this host');

if (mode !== '--list') syncRegistry(mode === '--write');

const rows = [];
const privateExports = [];
function record(kind, file, name, line = 0) {
  rows.push({ key: [kind, file, name.replace(/[\t\r\n]+/g, ' ')].join('\t'), line });
}
const files = readdirSync(dir, {recursive: true}).filter(f => f.endsWith('.ts'));
const program = ts.createProgram(files.map(f => dir + f), { noLib: true, noResolve: true });
const checker = program.getTypeChecker();
const errors = program.getSyntacticDiagnostics();
if (errors.length) throw Error(ts.flattenDiagnosticMessageText(errors[0].messageText, '\n'));
const registry = readFileSync(root + 'src/nodelib.rs', 'utf8').match(/pub const BUILTINS[^=]+=\s*&\[([^\]]+)\]/);
if (!registry) throw Error('Cannot locate the builtin registry');
const known = new Set(Array.from(registry[1].matchAll(/"([^"]+)"/g), m => m[1]));
for (const spec of builtinModules) {
  const name = spec.replace(/^node:/, '');
  if (name.startsWith('_')) continue;
  const file = name + '.ts';
  if (!known.has(name) || !existsSync(dir + file)) {
    record('module', name, known.has(name) ? 'missing implementation' : 'unregistered');
    continue;
  }
  const sf = program.getSourceFile(dir + file);
  const symbols = checker.getExportsOfModule(checker.getSymbolAtLocation(sf));
  const exports = new Set(symbols.filter(s => s.flags & (ts.SymbolFlags.Value | ts.SymbolFlags.Alias)).map(s => s.name));
  // node:process exposes CLI switches as extra exports (e.g. --no-warnings).
  const keys = name === 'process'
    ? JSON.parse(execFileSync(process.execPath, ['--input-type=module', '-e',
        "import * as p from 'node:process'; console.log(JSON.stringify(Object.keys(p)))"], {env: {}, encoding: 'utf8'}))
    : Object.keys(await import('node:' + name));
  // Library files export helpers to each other. Only names on Node's ESM
  // namespace are public, including genuine names beginning with "_".
  if (sf.statements.some(s => ts.isExportDeclaration(s) && !s.isTypeOnly && !s.exportClause))
    throw Error('Resolve implementation stars before auditing ' + file); // noResolve above
  const hidden = [...exports].filter(k => k !== 'default' && !keys.includes(k)).sort();
  if (hidden.length) privateExports.push([name, hidden]);
  for (const key of keys) {
    if (key !== 'default' && key !== 'module.exports' && !key.startsWith('_') && !exports.has(key))
      record('export', name, key);
  }
}

if (mode !== '--list') {
  const path = root + 'src/nodelib.rs';
  const text = readFileSync(path, 'utf8');
  const pattern = /const PRIVATE_EXPORTS:[^=]+= &\[\n[^;]*\n\];/g;
  if (text.match(pattern)?.length !== 1) throw Error('Missing or ambiguous PRIVATE_EXPORTS');
  const rows = privateExports.map(([name, keys]) =>
    '    (' + JSON.stringify(name) + ', &[' + keys.map(k => JSON.stringify(k)).join(', ') + ']),');
  const next = text.replace(pattern, () =>
    'const PRIVATE_EXPORTS: &[(&str, &[&str])] = &[\n' + rows.sort().join('\n') + '\n];');
  if (mode === '--write') writeFileSync(path, next);
  else if (text !== next) throw Error('Builtin export drift. Review the changes, then run audit.mjs --write');
}

// Track uses of the library's forwarding helpers, not their single shared throw.
const wrappers = new Set(['notYet', 'notSupported', 'notImplemented', 'webNotSupported', 'noBytes', 'unsupported']);
for (const file of files) {
  const sf = program.getSourceFile(dir + file);
  const helpers = new Set(sf.statements.filter(ts.isFunctionDeclaration)
    .map(f => f.name?.text).filter(n => wrappers.has(n)));
  function visit(n) {
    if (ts.isFunctionDeclaration(n) && helpers.has(n.name?.text)) return;
    if (ts.isCallExpression(n) && ts.isIdentifier(n.expression) &&
        (n.expression.text === '__tsn2_unsupported' || helpers.has(n.expression.text))) {
      record('guard', file, n.getText(sf), sf.getLineAndCharacterOfPosition(n.getStart(sf)).line + 1);
    } else if (ts.isThrowStatement(n) && n.expression.getText(sf).includes('not supported yet')) {
      record('guard', file, n.expression.getText(sf), sf.getLineAndCharacterOfPosition(n.getStart(sf)).line + 1);
    }
    ts.forEachChild(n, visit);
  }
  visit(sf);
}
rows.sort((a, b) => a.key < b.key ? -1 : a.key > b.key ? 1 : a.line - b.line);
const snapshot = rows.map(r => r.key + '\n').join('');
if (mode === '--write') writeFileSync(baseline, snapshot);
if (mode === '--list') {
  for (const r of rows) console.log(r.line ? r.key.replace('.ts\t', '.ts:' + r.line + '\t') : r.key);
}
if (mode === '--check') {
  const previous = readFileSync(baseline, 'utf8');
  if (previous !== snapshot) {
    const delta = new Map();
    for (const [data, d] of [[previous, -1], [snapshot, 1]]) {
      for (const key of data.trimEnd().split('\n')) delta.set(key, (delta.get(key) ?? 0) + d);
    }
    for (const [key, count] of delta) if (count) console.error(count > 0 ? '+' : '-', Math.abs(count), key);
    console.error('Review changes and run --write to update the inventory.');
    process.exitCode = 1;
  }
}
for (const kind of ['module', 'export', 'guard'])
  console.error(kind, rows.filter(r => r.key.startsWith(kind + '\t')).length);
