// Port of Node.js v24.22.2 lib/test/reporters.js, internal/test_runner/reporter/{dot,utils,lcov}.js
// and the coverage formatter in internal/test_runner/utils.js.
// Copyright Joyent, Inc. and other Node contributors. See THIRD_PARTY_NOTICES.md for the MIT terms.
// Consumes test events supplied by the caller. The test runner and tap, spec and junit are not implemented.
import { Transform } from "../internal/streams.ts";
import type { TransformCallback } from "../internal/streams.ts";
import { inspect } from "../util.ts";
import { relative } from "../path.ts";
import process from "../process.ts";

declare function __tsn2_should_colorize(fd: number): boolean;

const color = __tsn2_should_colorize(2);
const green = color ? "\x1b[32m" : "";
const red = color ? "\x1b[31m" : "";
const yellow = color ? "\x1b[33m" : "";
const blue = color ? "\x1b[34m" : "";
const gray = color ? "\x1b[90m" : "";
const white = color ? "\x1b[39m" : "";
const reset = color ? "\x1b[0m" : "";

function formatFailure(data: any): string {
  const details = data.details;
  let prefix = red + "✖ ";
  let title = String(data.name);
  if (details?.duration_ms) title += " " + gray + "(" + details.duration_ms + "ms)" + white;
  if (details?.passed_on_attempt !== undefined) {
    title += " " + gray + "(passed on attempt " + details.passed_on_attempt + ")" + white;
  }
  if (data.skip !== undefined) {
    prefix = gray + "﹣ ";
    title += " # " + (typeof data.skip === "string" && data.skip.length ? data.skip : "SKIP");
  } else if (data.todo !== undefined) {
    prefix = yellow + "⚠ ";
    title += " # " + (typeof data.todo === "string" && data.todo.length ? data.todo : "TODO");
  } else if (data.expectFailure !== undefined) {
    title += " # EXPECTED FAILURE";
  }
  let report = prefix + title + white;
  if (details?.error) {
    const err = details.error.code === "ERR_TEST_FAILURE" ? details.error.cause : details.error;
    const message = inspect(err, { colors: __tsn2_should_colorize(1), breakLength: Infinity });
    report += "\n  " + message.split(/\r?\n/).join("\n  ") + "\n";
  }
  return report;
}


function uncovered(lines: any[]): string {
  const ranges: string[] = [];
  let previous: number | undefined;
  let start = 0;
  for (const entry of lines) {
    if (entry.count !== 0) continue;
    if (previous !== undefined && entry.line === previous + 1) {
      ranges[ranges.length - 1] = start + "-" + entry.line;
    } else {
      start = entry.line;
      ranges.push(String(start));
    }
    previous = entry.line;
  }
  return ranges.join(" ");
}

function paint(text: string, value: any): string {
  if (!color || value === undefined) return text;
  return (value > 90 ? green : value > 50 ? yellow : red) + text + blue;
}

// The dot reporter requests the table variant of internal/test_runner/utils.js.
function coverageReport(summary: any): string {
  const tree = Object.create(null);
  let longest = 0;
  let depth = 1;
  let lineWidth = 15;
  for (const file of summary.files) {
    const parts = relative(summary.workingDirectory, file.path).split("/");
    depth = Math.max(depth, parts.length);
    let at = tree;
    for (const part of parts) {
      longest = Math.max(longest, part.length);
      if (!at[part]) at[part] = Object.create(null);
      at = at[part];
    }
    at.file = file;
    lineWidth = Math.max(lineWidth, uncovered(file.lines).length);
  }

  let width = Math.max(longest + depth - 1 + (color ? 2 : 0), 9);
  const columns = process.stdout.columns;
  if (width > columns / 2) width = Math.floor(columns / 2);
  // Three percentage cells, their separators and padding for the outer cells.
  const fixed = 6 + 8 + 7 + 3 * 3 + 4;
  let tableWidth = width + fixed + lineWidth;
  const available = (columns || Infinity) - 2;
  if (tableWidth > available) {
    width = Math.min(available / 2, width);
    lineWidth = Math.max(available - fixed - width, 1);
    tableWidth = available;
  } else {
    lineWidth = Infinity;
  }

  const rule = "ℹ " + "-".repeat(tableWidth) + "\n";
  function row(name: string, level: number, values: any[], percent: any, lines: string): string {
    let text = name.padEnd(width - level);
    if (text.length > width - level) text = "…" + text.slice(text.length - (width - level) + 1);
    let result = "ℹ " + " ".repeat(level) + paint(text, percent);
    for (let i = 0; i < values.length; i++) {
      const value = values[i];
      const formatted = typeof value === "number" ? value.toFixed(2) : value;
      result += " | " + paint(formatted.padStart(i === 0 ? 6 : i === 1 ? 8 : 7), value);
    }
    if (lines.length > lineWidth) lines = lines.slice(0, lineWidth - 1) + "…";
    return result + " | " + lines + "\n";
  }
  function percentages(entry: any): number[] {
    return [entry.coveredLinePercent, entry.coveredBranchPercent, entry.coveredFunctionPercent];
  }
  function body(node: any, level: number): string {
    let result = "";
    for (const key of Object.keys(node)) {
      const file = node[key].file;
      if (file?.path) {
        const values = percentages(file);
        result += row(key, level, values, (values[0] + values[1] + values[2]) / 3, uncovered(file.lines));
      } else {
        result += row(key, level, ["", "", ""], undefined, "") + body(node[key], level + 1);
      }
    }
    return result;
  }

  return blue + "ℹ start of coverage report\n" + rule +
    row("file", 0, ["line %", "branch %", "funcs %"], undefined, "uncovered lines") + rule +
    body(tree, 0) + rule + row("all files", 0, percentages(summary.totals), undefined, "") + rule +
    "ℹ end of coverage report\n" + white;
}

function lineLength(): number {
  return Math.max(process.stdout.columns ?? 20, 20);
}

export async function* dot(source: AsyncIterable<any> | Iterable<any>): AsyncGenerator<string> {
  let count = 0;
  let columns = lineLength();
  const failures: any[] = [];
  const diagnostics: any[] = [];
  let coverage: any;
  for await (const event of source) {
    const type = event.type;
    const data = event.data;
    if (type === "test:pass" || type === "test:fail") {
      if (type === "test:pass") {
        yield green + "." + reset;
      } else {
        yield red + "X" + reset;
        failures.push(data);
      }
      if (++count === columns) {
        yield "\n";
        columns = lineLength();
        count = 0;
      }
    }
    if (type === "test:diagnostic" && data.level === "error") diagnostics.push(data);
    if (type === "test:coverage") coverage = data;
  }
  yield "\n";
  if (diagnostics.length) {
    for (const diagnostic of diagnostics) yield red + "ℹ " + diagnostic.message + white + "\n";
    if (coverage) yield coverageReport(coverage.summary);
  }
  if (failures.length) {
    yield "\n" + red + "Failed tests:" + white + "\n\n";
    for (const test of failures) yield formatFailure(test);
  }
}

class LcovReporter extends Transform {
  constructor(options?: any) {
    super({ ...options, writableObjectMode: true });
  }

  _transform(event: any, encoding: string, callback: TransformCallback): void {
    if (event.type !== "test:coverage") return callback(null);
    const summary = event.data.summary;
    const rows = ["TN:"];
    try {
      for (const file of summary.files) {
        rows.push("SF:" + relative(summary.workingDirectory, file.path));
        const hits: string[] = [];
        for (let j = 0; j < file.functions.length; j++) {
          const fn = file.functions[j];
          const name = fn.name || "anonymous_" + j;
          rows.push("FN:" + fn.line + "," + name);
          hits.push("FNDA:" + fn.count + "," + name);
        }
        for (const hit of hits) rows.push(hit);
        rows.push("FNF:" + file.totalFunctionCount, "FNH:" + file.coveredFunctionCount);
        for (let j = 0; j < file.branches.length; j++) {
          const branch = file.branches[j];
          rows.push("BRDA:" + branch.line + "," + j + ",0," + branch.count);
        }
        rows.push("BRF:" + file.totalBranchCount, "BRH:" + file.coveredBranchCount);
        const lines = file.lines.slice().sort((a: any, b: any) => a.line - b.line);
        for (const line of lines) rows.push("DA:" + line.line + "," + line.count);
        rows.push("LH:" + file.coveredLineCount, "LF:" + file.totalLineCount, "end_of_record");
      }
    } catch (error) {
      return callback(error as Error);
    }
    callback(null, rows.join("\n") + "\n");
  }
}

export function lcov(options?: any): Transform {
  return new LcovReporter(options);
}

export default { dot, lcov };
