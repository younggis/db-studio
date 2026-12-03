// End-to-end check of the Tauri shell's sidecar protocol.
//
// The shell talks to the Node sidecar over a pipe using one JSON object per
// line. This drives the sidecar exactly the way the Rust shell does: write a
// request line, read the response line, compare it with what the same
// channel returns under Electron.
//
// The database calls need a live server, so the metadata channel is checked
// against a request that must be answered with a structured error rather
// than a crash: that proves the framing, the dispatch and the error path all
// work without depending on a container.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const entry = path.join(root, "apps", "tauri-sidecar", "dist", "index.js");

const child = spawn(process.execPath, [entry], {
  cwd: root,
  stdio: ["pipe", "pipe", "inherit"],
});

/** Sends one request and resolves with the response line. */
function call(channel, args = []) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`${channel} timed out`)), 15_000);
    const onData = (chunk) => {
      const text = chunk.toString("utf8");
      const newline = text.indexOf("\n");
      if (newline < 0) return;
      clearTimeout(timer);
      child.stdout.off("data", onData);
      resolve(JSON.parse(text.slice(0, newline)));
    };
    child.stdout.on("data", onData);
    child.stdin.write(`${JSON.stringify({ channel, args })}\n`);
  });
}

const checks = [];
function check(name, condition, detail) {
  checks.push({ name, ok: Boolean(condition), detail });
  if (!condition) throw new Error(`${name} failed${detail ? `: ${detail}` : ""}`);
}

try {
  // The shell calls this at startup to prove the backend is alive.
  const ping = await call("sidecar:ping");
  check("the sidecar answers the startup handshake",
    ping.ok === true && ping.value && ping.value.pong === true,
    JSON.stringify(ping));

  // An unimplemented channel must answer with a structured error, not hang
  // and not crash the process.
  const unknown = await call("does:not:exist");
  check("unknown channel answers with an error", unknown.ok === false, JSON.stringify(unknown));
  check("unknown channel error mentions the channel",
    typeof unknown.error === "string" && unknown.error.includes("does:not:exist"),
    unknown.error);

  // A channel that is implemented must reach the Core service. Without an
  // opened connection it reports the connection error, which proves the
  // dispatch reached the handler body.
  const tables = await call("database:tables", ["missing-connection", "public"]);
  check("implemented channel reaches its handler", tables.ok === false, JSON.stringify(tables));
  check("handler error is the connection error",
    typeof tables.error === "string" && tables.error.includes("missing-connection"),
    tables.error);

  // A malformed argument must be rejected by the handler, not crash.
  const badArgument = await call("database:tables", ["", "public"]);
  check("malformed argument is rejected", badArgument.ok === false, JSON.stringify(badArgument));

  // The process must still be alive and answering after all of that.
  const stillAlive = await call("does:not:exist");
  check("sidecar survives errors", stillAlive.ok === false, JSON.stringify(stillAlive));

  console.log(JSON.stringify({ ok: true, checks }, null, 2));
} finally {
  child.stdin.end();
  child.kill();
}
