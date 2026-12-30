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
import { resolveCargoReleaseDir, withRustToolchain } from "./lib/process-env.mjs";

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

const releaseDir = resolveCargoReleaseDir(path.join(root, "src-tauri"));

// Remove any legacy staged Node sidecar directory — backend is now 100% pure Rust.
const legacySidecar = path.join(releaseDir, "sidecar");
if (fs.existsSync(legacySidecar)) {
  fs.rmSync(legacySidecar, { recursive: true, force: true });
  console.log(`tauri app: removed legacy sidecar dir ${legacySidecar}`);
}

// Keep the packaged GDAL runtime in sync for unpackaged runs/tests; a full
// `tauri build` copies the same resources through tauri.windows.conf.json.
const gdalFrom = path.join(root, "apps", "desktop", "resources", "gdal");
const gdalTo = path.join(releaseDir, "gdal");
fs.rmSync(gdalTo, { recursive: true, force: true });
fs.cpSync(gdalFrom, gdalTo, { recursive: true, dereference: true });
console.log(`tauri app: gdal runtime staged at ${gdalTo}`);
