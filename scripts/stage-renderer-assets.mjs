// Stages the static assets the renderer loads at run time.
//
// The renderer loads the Monaco editor from `monaco/vs/...` relative to the
// document, not through the bundler: the editor is a directory of files the
// loader fetches on demand. The previous build copied that directory in
// through its extra-resources hook; the Tauri build has to put it in the same
// place, or the first page load throws
// `Unexpected token '<'` when a missing file comes back as an HTML error
// page and is parsed as a script.
//
// Copy into frontendDist so Tauri serves these files at /monaco/vs.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outDir = path.join(root, "src-tauri", "frontend-dist");

// Resolve the package through the desktop app, which is what declares it.
const monacoPackage = path.join(root, "apps", "desktop", "node_modules", "monaco-editor");
const monacoSource = path.join(monacoPackage, "min", "vs");
if (!fs.existsSync(monacoSource)) {
  console.error(`renderer-assets: monaco is not installed at ${monacoPackage}`);
  process.exit(1);
}

const monacoTarget = path.join(outDir, "monaco", "vs");
fs.mkdirSync(path.dirname(monacoTarget), { recursive: true });
fs.cpSync(monacoSource, monacoTarget, { recursive: true });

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
