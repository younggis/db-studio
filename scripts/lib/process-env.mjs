// Locates the Rust toolchain for scripts that shell out to `cargo`/`tauri`.
//
// A developer shell on Windows often has cargo installed under
// `%USERPROFILE%\.cargo\bin` without it being on the PATH that pnpm inherits.
// The Tauri CLI resolves `cargo metadata` itself, so the build fails with
// "program not found" unless the directory is visible. CI has cargo on the
// PATH already, in which case this is a no-op.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

function findNewestDir(base) {
  if (!fs.existsSync(base)) return undefined;
  const entries = fs.readdirSync(base, { withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .map((entry) => entry.name)
    .sort()
    .reverse();
  return entries[0] ? path.join(base, entries[0]) : undefined;
}

function getPathKey(env) {
  return Object.keys(env).find((key) => key.toLowerCase() === "path") ?? "PATH";
}

function getPathValue(env) {
  const key = getPathKey(env);
  return env[key] ?? "";
}

function setPathValue(env, value) {
  const next = { ...env };
  const key = getPathKey(next);
  for (const existing of Object.keys(next)) {
    if (existing.toLowerCase() === "path" && existing !== key) {
      delete next[existing];
    }
  }
  next[key] = value;
  return next;
}

function withMsvcLinker(env) {
  if (process.platform !== "win32") return env;
  const currentPath = getPathValue(env);
  const pathEntries = currentPath.split(path.delimiter).filter(Boolean);
  const hasLink = pathEntries.some((dir) => fs.existsSync(path.join(dir, "link.exe")));
  if (hasLink && env.LIB) return env;

  const directMsvcRoots = [
    "D:\\BuildTools\\VC\\Tools\\MSVC",
    "C:\\BuildTools\\VC\\Tools\\MSVC",
  ];
  let msvcVersionDir;
  for (const root of directMsvcRoots) {
    const candidate = findNewestDir(root);
    if (candidate && fs.existsSync(path.join(candidate, "bin", "Hostx64", "x64", "link.exe"))) {
      msvcVersionDir = candidate;
      break;
    }
  }
  const vsRoots = [
    "C:\\Program Files (x86)\\Microsoft Visual Studio",
    "C:\\Program Files\\Microsoft Visual Studio",
    "D:\\Microsoft Visual Studio",
  ];
  if (!msvcVersionDir) for (const vsRoot of vsRoots) {
    if (!fs.existsSync(vsRoot)) continue;
    for (const year of fs.readdirSync(vsRoot).sort().reverse()) {
      const yearDir = path.join(vsRoot, year);
      if (!fs.statSync(yearDir).isDirectory()) continue;
      for (const edition of ["BuildTools", "Community", "Professional", "Enterprise"]) {
        const candidate = findNewestDir(path.join(yearDir, edition, "VC", "Tools", "MSVC"));
        if (candidate && fs.existsSync(path.join(candidate, "bin", "Hostx64", "x64", "link.exe"))) {
          msvcVersionDir = candidate;
          break;
        }
      }
      if (msvcVersionDir) break;
    }
    if (msvcVersionDir) break;
  }
  if (!msvcVersionDir) return env;

  const linkBin = path.join(msvcVersionDir, "bin", "Hostx64", "x64");
  const msvcLib = path.join(msvcVersionDir, "lib", "x64");
  const msvcInclude = path.join(msvcVersionDir, "include");
  const sdkLibVersion = findNewestDir("C:\\Program Files (x86)\\Windows Kits\\10\\Lib");
  const sdkIncVersion = findNewestDir("C:\\Program Files (x86)\\Windows Kits\\10\\Include");
  const libDirs = [msvcLib];
  if (sdkLibVersion) {
    for (const sub of ["ucrt", "um"]) {
      const dir = path.join(sdkLibVersion, sub, "x64");
      if (fs.existsSync(dir)) libDirs.push(dir);
    }
  }
  const incDirs = fs.existsSync(msvcInclude) ? [msvcInclude] : [];
  if (sdkIncVersion) {
    for (const sub of ["ucrt", "um", "shared"]) {
      const dir = path.join(sdkIncVersion, sub);
      if (fs.existsSync(dir)) incDirs.push(dir);
    }
  }
  const existingLib = env.LIB ? env.LIB.split(path.delimiter).filter(Boolean) : [];
  const existingInc = env.INCLUDE ? env.INCLUDE.split(path.delimiter).filter(Boolean) : [];
  const nextPath = hasLink ? currentPath : `${linkBin}${path.delimiter}${currentPath}`;
  return {
    ...setPathValue(env, nextPath),
    LIB: [...new Set([...libDirs, ...existingLib])].join(path.delimiter),
    INCLUDE: [...new Set([...incDirs, ...existingInc])].join(path.delimiter),
  };
}

function withSccache(env) {
  if (env.RUSTC_WRAPPER) return env;
  const sccacheName = process.platform === "win32" ? "sccache.exe" : "sccache";
  const pathEntries = getPathValue(env).split(path.delimiter).filter(Boolean);
  const found = pathEntries.some((dir) => fs.existsSync(path.join(dir, sccacheName)));
  return found ? { ...env, RUSTC_WRAPPER: "sccache" } : env;
}

/**
 * Resolves the Cargo release output directory for a crate root, honoring
 * `CARGO_TARGET_DIR` so `src-tauri` and `crates` can share one build cache.
 */
export function resolveCargoReleaseDir(manifestDir, env = process.env) {
  const targetDir = env.CARGO_TARGET_DIR?.trim()
    ? path.resolve(env.CARGO_TARGET_DIR.trim())
    : path.join(manifestDir, "target");
  return path.join(targetDir, "release");
}

export function withRustToolchain(env = process.env) {
  let resolved = { ...env };
  const nodeDir = path.dirname(process.execPath);
  const currentEntries = getPathValue(resolved).split(path.delimiter).filter(Boolean);
  const prepend = [];
  if (nodeDir && !currentEntries.some((dir) => dir.toLowerCase() === nodeDir.toLowerCase())) {
    prepend.push(nodeDir);
  }
  const name = process.platform === "win32" ? "cargo.exe" : "cargo";
  if (!currentEntries.some((directory) => directory && fs.existsSync(path.join(directory, name)))) {
    const cargoHome = resolved.CARGO_HOME || path.join(os.homedir(), ".cargo");
    const bin = path.join(cargoHome, "bin");
    if (fs.existsSync(path.join(bin, name))) {
      prepend.push(bin);
    }
  }
  if (prepend.length > 0) {
    resolved = setPathValue(resolved, [...prepend, ...currentEntries].join(path.delimiter));
  }
  return withSccache(withMsvcLinker(resolved));
}
