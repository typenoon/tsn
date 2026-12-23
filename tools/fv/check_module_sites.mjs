// Test oracle for trusted --check-v2 requests, on the original filesystem.
// Read sources as data. Do not load application modules or run their code.
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";

// Use the compiler already installed for the Node compatibility tests.
const ts = createRequire(new URL("../node-compat/package.json", import.meta.url))("typescript");

function compare(group, index, text, expected, actual, totals) {
  function fail(reason) {
    throw Error(`${group} sites: file ${index}, ${reason}`);
  }
  // TypeScript positions use UTF-16. tsrs records byte positions including
  // leading trivia. Consume each prefix once, even in a large barrel file.
  let cursor = 0, bytes = 0;
  function offset(position) {
    if (position < cursor || position > text.length) fail("invalid source position");
    bytes += Buffer.byteLength(text.slice(cursor, position));
    cursor = position;
    return bytes;
  }

  let next = 0;
  for (const [kind, literal] of expected) {
    if (!ts.isStringLiteralLike(literal)) fail("expected a literal module specifier");
    const start = offset(literal.pos);
    const end = offset(literal.end);
    const site = actual[next++];
    if (!site || site.kind !== kind || site.loader !== "import" || site.text !== literal.text ||
        site.start !== start || site.end !== end) {
      fail(`request ${next}, expected ${kind} at ${start}..${end}`);
    }
    totals[kind]++;
  }
  if (actual.length !== next) fail(`unexpected request ${next + 1}`);
}

function checkFile(file, index, totals) {
  const text = ts.sys.readFile(file.path);
  if (text === undefined) throw Error(`module sites: file ${index}, cannot read original source`);
  const source = ts.createSourceFile(file.path, text, ts.ScriptTarget.Latest);
  if (source.parseDiagnostics.length) {
    throw Error(`module sites: file ${index}, parse error TS${source.parseDiagnostics[0].code}`);
  }

  // The graph groups calls separately from declarations. Compare in source
  // order within each group, including repeated uses of the same specifier.
  const declarations = [], calls = [];
  for (const statement of source.statements) {
    if (ts.isImportDeclaration(statement) && !statement.importClause?.isTypeOnly) {
      declarations.push(["import", statement.moduleSpecifier]);
    } else if (ts.isExportDeclaration(statement) && !statement.isTypeOnly && statement.moduleSpecifier) {
      declarations.push(["export", statement.moduleSpecifier]);
    }
  }
  const wrappers = ts.OuterExpressionKinds.Parentheses | ts.OuterExpressionKinds.Assertions;
  ts.forEachChildRecursively(source, node => {
    // An import type is not a call. Skip computed arguments and import options.
    if (!ts.isCallExpression(node) || node.expression.kind !== ts.SyntaxKind.ImportKeyword ||
        node.arguments.length !== 1) return;
    const argument = ts.skipOuterExpressions(node.arguments[0], wrappers);
    if (ts.isStringLiteralLike(argument)) calls.push(["dynamic", argument]);
  });
  compare("static", index, text, declarations,
          file.sites.filter(site => site.kind === "import" || site.kind === "export"), totals);
  compare("dynamic", index, text, calls, file.sites.filter(site => site.kind === "dynamic"), totals);
  totals.files++;
}

const requests = process.argv.slice(2);
if (!requests.length) throw Error("usage: node tools/fv/check_module_sites.mjs REQUEST.json ...");
for (const path of requests) {
  const { files } = JSON.parse(readFileSync(path, "utf8"));
  if (!Array.isArray(files) || !files.length) throw Error("missing graph files");
  const totals = { files: 0, import: 0, export: 0, dynamic: 0 };
  for (const [i, file] of files.entries()) checkFile(file, i, totals);
  console.log(`MODULE_SITES_OK ts=${ts.version} files=${totals.files} imports=${totals.import} exports=${totals.export} dynamic=${totals.dynamic}`);
}
