import assert from "node:assert/strict";
import { services } from "./sql-test-services.mjs";

const db = services.sqlserver;
const session = "SELECT @@SPID AS id, @@TRANCOUNT AS depth, SESSION_CONTEXT(N'dbstudio_probe') AS marker";
const first = await db.query(session);
await db.query("EXEC sys.sp_set_session_context @key=N'dbstudio_probe', @value=42");
const clean = await db.query(session);
assert.equal(clean.rows[0].id, first.rows[0].id);
assert.equal(clean.rows[0].marker, null);
await assert.rejects(db.query("THROW 50000, 'pool test', 1"));
const ids = new Set();
const start = Date.now();
const rounds = Number(process.env.POOL_ROUNDS ?? 50);
for (let i = 0; i < rounds; i++) {
  const results = await Promise.all(Array.from({length: 32}, () => db.query(session)));
  for (const {rows: [row]} of results) {
    ids.add(row.id);
    assert.equal(row.depth, 0);
    assert.equal(row.marker, null);
  }
}
assert.ok(ids.size <= 4);
console.log({queries: rounds * 32, sessions: ids.size, ms: Date.now() - start});
await new Promise(resolve => setTimeout(resolve, 1600));
assert.equal(process.getActiveResourcesInfo().filter(t => t === "TCPSocketWrap").length, 0);
