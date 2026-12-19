// Stages the static assets the renderer loads at run time.
//
// Copy into frontendDist so Tauri serves these files at /monaco/vs.
// Skips copying when the exact same monaco-editor version is already staged.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outDir = path.join(root, "src-tauri", "frontend-dist");

const monacoPackage = path.join(root, "apps", "desktop", "node_modules", "monaco-editor");
const monacoSource = path.join(monacoPackage, "min", "vs");
if (!fs.existsSync(monacoSource)) {
  console.error(`renderer-assets: monaco is not installed at ${monacoPackage}`);
  process.exit(1);
}

const monacoPkgJson = path.join(monacoPackage, "package.json");
const expectedVersion = `${fs.existsSync(monacoPkgJson)
  ? JSON.parse(fs.readFileSync(monacoPkgJson, "utf8")).version ?? "unknown"
  : "unknown"}-slim`;

const monacoTarget = path.join(outDir, "monaco", "vs");
const versionMarker = path.join(outDir, "monaco", ".version");
const loaderCheck = path.join(monacoTarget, "loader.js");

if (
  fs.existsSync(loaderCheck)
  && fs.existsSync(versionMarker)
  && fs.readFileSync(versionMarker, "utf8").trim() === expectedVersion
) {
  console.log(`renderer-assets: monaco/vs already staged (${expectedVersion}), skipping copy`);
  process.exit(0);
}

fs.rmSync(monacoTarget, { recursive: true, force: true });
fs.mkdirSync(path.dirname(monacoTarget), { recursive: true });
const SKIP_MONACO_WORKERS = /(?:^|[\\/])(?:ts|css|html)\.worker[^\\/]*\.js$/i;
fs.cpSync(monacoSource, monacoTarget, {
  recursive: true,
  filter: (src) => !SKIP_MONACO_WORKERS.test(src),
});
fs.writeFileSync(versionMarker, `${expectedVersion}\n`);

const bytes = directorySize(monacoTarget);
console.log(`renderer-assets: monaco/vs staged (${(bytes / 1024 / 1024).toFixed(1)} MiB)`);

function directorySize(directory) {
  let total = 0;
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    const full = path.join(directory, entry.name);
    total += entry.isDirectory() ? directorySize(full) : fs.statSync(full).size;
  }
  return total;
}
