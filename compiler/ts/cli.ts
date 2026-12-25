import process from "node:process";
import { explain } from "./catalog.ts";
import { buildCommand, coreCommand, driver } from "./driver.ts";
import { version } from "./env.ts";
import { report } from "./report.ts";

const usage = `usage: tsn run [options] <entry.ts | tsconfig.json | dir> [--] [args...]   compile (cached), link and run
       tsn build <entry.ts | tsconfig.json | dir> -o <executable>              write an executable
       tsn build --staticlib [--rust-bindings] <entry.ts> -o <library.a>       write an archive, C header and optional Rust declarations
       tsn build <entry.ts | tsconfig.json | dir>                              write the C (TSN_OUT, default out.c)
       tsn check <entry.ts | tsconfig.json | dir>                              type check and verify compilation
       tsn audit [options] <entry.ts | tsconfig.json | dir>                    audit LIR for type-divergence & deopts
       tsn explain [<code> | --list]                                           explain a diagnostic code`;

const optionsHint = "run `tsn run --help` or `tsn audit --help` for options";

function main(args: string[]): number {
  if (process.env.TSN_V2 === "0") {
    console.error("tsn: V1 has been removed; TSN_V2=0 is no longer supported");
    return 2;
  }
  const command = args[0];
  const rest = args.slice(1);
  switch (command) {
    case "--version": case "-V": case "version":
      console.log("tsn " + version);
      return 0;
    case "--help": case "-h":
      console.log(`tsn ${version} — ahead-of-time TypeScript-to-native compiler\n\n${usage}
       tsn report --title <summary> [options]                                  submit an explicit bug/perf report
       tsn --version                                                           print version

Entry files: .ts, .mts, .cts, .tsx, .js, .mjs, .cjs

${optionsHint}; opt out of anonymous telemetry with TSN_NO_TELEMETRY=1 or DO_NOT_TRACK=1`);
      return 0;
    case "explain": return explain(rest);
    case "report": return report(rest);
    case "run": return driver(command, rest);
    case "build": return buildCommand(rest);
    case "check": case "audit": return coreCommand(command, rest);
    default:
      console.error(usage + "\n" + optionsHint);
      return 2;
  }
}

try {
  process.exitCode = main(process.argv.slice(2));
} catch (error) {
  console.error(`tsn: ${(error as Error).message}`);
  process.exitCode = 2;
}
