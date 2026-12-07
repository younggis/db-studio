// Builds the renderer and sidecar that `tauri build` embeds.
//
// `--legacy` selects the Windows Server 2012 R2 payload: the sidecar targets
// Node 18, replaces `node:sqlite` with the better-sqlite3 shim and carries the
// Node 18 runtime. Both variants write to the same `dist/bundle`, because the
// Tauri config maps exactly one directory to `sidecar` — a second mapping for
// the same target makes the MSI generator install every file twice (ICE30).
import { execFileSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const legacy = process.argv.includes("--legacy");
const pnpm = process.env.npm_execpath;

if (!pnpm) throw new Error("Run this script through pnpm so npm_execpath is set.");

function run(command, args, cwd = root) {
  execFileSync(command, args, { cwd, stdio: "inherit", env: process.env });
}

const sidecar = ["--filter", "@db-studio/tauri-sidecar", "exec", "node", "build.mjs"];
if (legacy) sidecar.push("--legacy");
console.log(`tauri assets: sidecar (${legacy ? "legacy" : "modern"})`);
run(process.execPath, [pnpm, ...sidecar]);

console.log("tauri assets: renderer");
run(process.execPath, [
  pnpm,
  "--filter",
  "@db-studio/desktop",
  "exec",
  "vite",
  "build",
  "--mode",
  "tauri",
  "--outDir",
  "../../src-tauri/frontend-dist",
  "--emptyOutDir",
]);

console.log("tauri assets: monaco and renderer support files");
run(process.execPath, [path.join(root, "scripts", "stage-renderer-assets.mjs")]);
