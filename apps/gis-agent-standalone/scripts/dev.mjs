import { spawn } from "node:child_process";

const isWin = process.platform === "win32";
const pnpmCmd = isWin ? "pnpm.cmd" : "pnpm";

const children = [
  spawn(pnpmCmd, ["run", "dev:server"], { stdio: "inherit", env: process.env }),
  spawn(pnpmCmd, ["run", "dev:web"], { stdio: "inherit", env: process.env }),
];

let exiting = false;
function shutdown(code = 0) {
  if (exiting) return;
  exiting = true;
  for (const child of children) {
    if (!child.killed) child.kill("SIGTERM");
  }
  process.exit(code);
}

for (const child of children) {
  child.on("exit", (code) => {
    if (!exiting) shutdown(code ?? 0);
  });
}

process.on("SIGINT", () => shutdown(0));
process.on("SIGTERM", () => shutdown(0));
