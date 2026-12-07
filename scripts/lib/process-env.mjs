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

export function withRustToolchain(env = process.env) {
  const name = process.platform === "win32" ? "cargo.exe" : "cargo";
  const directories = (env.PATH ?? "").split(path.delimiter);
  if (directories.some((directory) => directory && fs.existsSync(path.join(directory, name)))) {
    return env;
  }
  const cargoHome = env.CARGO_HOME || path.join(os.homedir(), ".cargo");
  const bin = path.join(cargoHome, "bin");
  if (!fs.existsSync(path.join(bin, name))) return env;
  return { ...env, PATH: `${bin}${path.delimiter}${env.PATH ?? ""}` };
}
