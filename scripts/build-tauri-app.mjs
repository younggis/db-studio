// Builds the Tauri application for local runs and the E2E suite.
//
// This is the fast path between `build:tauri-assets` and `tauri build`: it
// compiles the shell with the default (modern) configuration and stages the
// sidecar where an unpackaged build looks for it. `tauri build` additionally
// produces the installers; this script only produces
// `src-tauri/target/release/db-studio-desktop.exe` plus its runtime files.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { withRustToolchain } from "./lib/process-env.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const pnpm = process.env.npm_execpath;
if (!pnpm) throw new Error("Run this script through pnpm so npm_execpath is set.");

function run(command, args, cwd = root) {
  execFileSync(command, args, { cwd, stdio: "inherit", env: withRustToolchain() });
}

console.log("tauri app: renderer and sidecar");
run(process.execPath, [pnpm, "run", "build:tauri-assets"]);

console.log("tauri app: release build");
run("cargo", ["build", "--release", "--manifest-path", path.join("src-tauri", "Cargo.toml")]);

// An unpackaged build resolves the sidecar next to the executable first. A
// previous `tauri build` may have left the other channel's bundle there, so
// the freshly built bundle is copied over it.
const from = path.join(root, "apps", "tauri-sidecar", "dist", "bundle");
const to = path.join(root, "src-tauri", "target", "release", "sidecar");
fs.rmSync(to, { recursive: true, force: true });
fs.cpSync(from, to, { recursive: true, dereference: true });
console.log(`tauri app: sidecar staged at ${to}`);

// Keep the packaged GDAL runtime in sync for unpackaged runs/tests; a full
// `tauri build` copies the same resources through tauri.windows.conf.json.
const gdalFrom = path.join(root, "apps", "desktop", "resources", "gdal");
const gdalTo = path.join(root, "src-tauri", "target", "release", "gdal");
fs.rmSync(gdalTo, { recursive: true, force: true });
fs.cpSync(gdalFrom, gdalTo, { recursive: true, dereference: true });
console.log(`tauri app: gdal runtime staged at ${gdalTo}`);
