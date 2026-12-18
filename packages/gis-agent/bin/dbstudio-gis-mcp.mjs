#!/usr/bin/env node
import { runGisMcpCli } from "../dist/index.js";

const args = process.argv.slice(2);
const files = [];
let outputDir;
let yes = false;
let autoApproveTempSteps = false;

function usage() {
  console.log(`Usage: dbstudio-gis-mcp --file <path> [--file <path>...] [options]

Options:
  --file, --files <path>   Input vector file (repeatable)
  --output-dir <dir>       Allowed export directory
  --yes                    Auto-approve L3 export/write requests
  --auto-approve-temp      Auto-approve temporary L2 steps (--yes also allows L3)
  --help                   Show this help

The process speaks newline-delimited JSON-RPC MCP on stdin/stdout.`);
}

for (let index = 0; index < args.length; index += 1) {
  const arg = args[index];
  if (arg === "--help" || arg === "-h") {
    usage();
    process.exit(0);
  } else if (arg === "--file" || arg === "--files") {
    const value = args[++index];
    if (!value) throw new Error(`${arg} requires a path`);
    files.push(value);
  } else if (arg.startsWith("--file=") || arg.startsWith("--files=")) {
    files.push(arg.slice(arg.indexOf("=") + 1));
  } else if (arg === "--output-dir") {
    outputDir = args[++index];
    if (!outputDir) throw new Error("--output-dir requires a directory");
  } else if (arg.startsWith("--output-dir=")) {
    outputDir = arg.slice("--output-dir=".length);
  } else if (arg === "--yes") {
    yes = true;
  } else if (arg === "--auto-approve-temp") {
    autoApproveTempSteps = true;
  } else {
    throw new Error(`Unknown argument: ${arg}`);
  }
}

if (files.length === 0) {
  usage();
  process.exit(2);
}

runGisMcpCli({ files, outputDir, yes, autoApproveTempSteps }).catch((error) => {
  console.error(error instanceof Error ? error.message : String(error));
  process.exit(1);
});
