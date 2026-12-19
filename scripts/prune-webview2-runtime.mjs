// Prunes non-essential Edge browser modules and unused locales from the bundled
// WebView2 109 fixed runtime (`src-tauri/webview2-runtime`) to shrink the
// Windows Server 2012 R2 installer without affecting WebView2 rendering or JS.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const KEEP_LOCALES = new Set(["zh-cn.pak", "zh-tw.pak", "en-us.pak"]);

const REMOVE_ENTRIES = [
  "WidevineCdm",
  "PdfPreview",
  "mspdf.dll",
  "nacl_irt_x86_64.nexe",
  "oneauth.dll",
  "MEIPreload",
  "Trust Protection Lists",
  "Notifications",
];

function sizeOf(target) {
  if (!fs.existsSync(target)) return 0;
  const stat = fs.statSync(target);
  if (!stat.isDirectory()) return stat.size;
  let total = 0;
  for (const entry of fs.readdirSync(target, { withFileTypes: true })) {
    total += sizeOf(path.join(target, entry.name));
  }
  return total;
}

export function pruneWebview2Runtime(runtimeDir = path.join(root, "src-tauri", "webview2-runtime")) {
  if (!fs.existsSync(runtimeDir)) return { removedFiles: 0, savedBytes: 0 };
  let removedFiles = 0;
  let savedBytes = 0;

  const localesDir = path.join(runtimeDir, "Locales");
  if (fs.existsSync(localesDir)) {
    for (const name of fs.readdirSync(localesDir)) {
      if (KEEP_LOCALES.has(name.toLowerCase())) continue;
      const full = path.join(localesDir, name);
      savedBytes += sizeOf(full);
      fs.rmSync(full, { recursive: true, force: true });
      removedFiles += 1;
    }
  }

  for (const rel of REMOVE_ENTRIES) {
    const full = path.join(runtimeDir, rel);
    if (!fs.existsSync(full)) continue;
    savedBytes += sizeOf(full);
    fs.rmSync(full, { recursive: true, force: true });
    removedFiles += 1;
  }

  if (removedFiles > 0) {
    console.log(
      `webview2-runtime: pruned ${removedFiles} unused entries, saved ${(savedBytes / 1024 / 1024).toFixed(1)} MiB`,
    );
  }
  return { removedFiles, savedBytes };
}

if (
  process.argv[1]
  && path.resolve(process.argv[1]) === path.resolve(fileURLToPath(import.meta.url))
) {
  pruneWebview2Runtime();
}
