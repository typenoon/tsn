// Build-time only. Both the resolver and node:module follow the same Node release.
import { readFileSync, writeFileSync } from 'node:fs';
import { builtinModules, isBuiltin } from 'node:module';

function list(names, indent, width) {
  const lines = [];
  let line = indent;
  for (const name of names) {
    const item = JSON.stringify(name) + ',';
    if (line.length + item.length > width) {
      lines.push(line.trimEnd());
      line = indent;
    }
    line += item + ' ';
  }
  return [...lines, line.trimEnd()].join('\n');
}

export function syncRegistry(write) {
  const prefixOnly = [];
  const names = [];
  for (const id of builtinModules) {
    const name = id.replace(/^node:/, '');
    if (!/^[a-zA-Z0-9_/-]+$/.test(name) || !isBuiltin('node:' + name) || isBuiltin(name) !== (name === id))
      throw Error('Review builtin spelling: ' + id);
    if (name.startsWith('_')) continue; // Internal aliases are visible in module.builtinModules only.
    names.push(name);
    if (id !== name) prefixOnly.push(name);
  }
  if (new Set(names).size !== names.length) throw Error('Duplicate public builtin');
  const registry = 'pub const BUILTINS: &[&str] = &[\n' + list(names.sort(), '    ', 150) +
    '\n];\nconst PREFIX_ONLY: &[&str] = &[' + prefixOnly.sort().map(x => JSON.stringify(x)).join(', ') + '];';
  const resolver = 'const builtins = new Set([\n' + list(names, '  ', 120) +
    '\n]);\nconst prefixOnly = new Set([' + prefixOnly.map(x => JSON.stringify(x)).join(', ') + ']);';
  const runtime = 'export const builtinModules: string[] = [\n' + list(builtinModules, '  ', 120) + '\n];';
  for (const [file, pattern, replacement] of [
    ['src/nodelib.rs', /pub const BUILTINS:[^;]+;\nconst PREFIX_ONLY:[^;]+;/g, registry],
    ['compiler/ts/npm.ts', /const builtins = new Set\([^;]+;\nconst prefixOnly = new Set\([^;]+;/g, resolver],
    ['lib/node/module.ts', /export const builtinModules: string\[\] = \[[^;]+;/g, runtime],
  ]) {
    const path = new URL('../../' + file, import.meta.url);
    const text = readFileSync(path, 'utf8');
    if (text.match(pattern)?.length !== 1) throw Error('Missing or ambiguous registry in ' + file);
    const next = text.replace(pattern, () => replacement);
    if (text === next) continue;
    if (!write) throw Error('Builtin registry drift in ' + file + '. Review node:module, then run audit.mjs --write');
    writeFileSync(path, next);
  }
}
