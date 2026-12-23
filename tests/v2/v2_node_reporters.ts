import reporters, { dot, lcov } from "node:test/reporters";
import { Transform } from "node:stream";

const summary = {
  workingDirectory: "/project",
  totals: { coveredFunctionPercent: 50, coveredBranchPercent: 50, coveredLinePercent: 66.667 },
  files: [{
    coveredFunctionPercent: 50, coveredBranchPercent: 50, coveredLinePercent: 66.667,
    path: "/project/lib/one.ts",
    functions: [{ line: 2, count: 4, name: "run" }, { line: 5, count: 0, name: "" }],
    branches: [{ line: 4, count: 2 }, { line: 5, count: 0 }],
    lines: [{ line: 5, count: 0 }, { line: 2, count: 4 }, { line: 4, count: 2 }],
    coveredFunctionCount: 1, totalFunctionCount: 2, coveredBranchCount: 1, totalBranchCount: 2,
    coveredLineCount: 2, totalLineCount: 3,
  }],
};
const coverage = { type: "test:coverage", data: { summary } };

async function* events(): AsyncGenerator<any, void> {
  yield { type: "test:start" };
  yield coverage;
  for (let i = 0; i < 20; i++) yield { type: "test:pass" };
  yield { type: "test:fail", data: { name: "slow", details: { duration_ms: 2, error: { code: "ERR_TEST_FAILURE", cause: "reason" } } } };
  yield { type: "test:fail", data: { name: "later", todo: true } };
  yield { type: "test:fail", data: { name: "skip", skip: "busy" } };
  yield { type: "test:fail", data: { name: "fails", expectFailure: true } };
  yield { type: "test:diagnostic", data: { level: "info", message: "ignore" } };
  yield { type: "test:diagnostic", data: { level: "error", message: "problem" } };
}

async function main() {
  console.log("exports", reporters.dot === dot, reporters.lcov === lcov);
  const chunks: string[] = [];
  for await (const chunk of dot(events())) chunks.push(chunk);
  console.log(JSON.stringify(chunks));
  for await (const chunk of dot([coverage] as any)) console.log(JSON.stringify(chunk));
  const full: string[] = [];
  for await (const chunk of dot(Array(20).fill({ type: "test:pass" }) as any)) full.push(chunk);
  console.log("wrap", JSON.stringify(full.slice(-2)));
  // Node 22 declarations type lcov as a stream instance. Node 24 exposes a factory.
  const LCOV = lcov as unknown as { (): Transform; new (options: {readableObjectMode: boolean}): Transform };
  for (const reporter of [LCOV(), new LCOV({ readableObjectMode: true })]) {
    const parts: string[] = [];
    console.log("transform", reporter instanceof Transform, reporter.writableObjectMode);
    reporter.on("data", (chunk: any) => parts.push(typeof chunk + ":" + String(chunk)));
    reporter.write({ type: "test:pass" });
    reporter.write(coverage);
    reporter.end({ type: "test:coverage", data: { summary: { files: [] } } });
    console.log(JSON.stringify(parts), summary.files[0].lines[0].line);
  }
}
main().catch(e => { console.error(e); process.exitCode = 1; });
