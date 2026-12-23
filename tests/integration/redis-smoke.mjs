import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  databaseEngines,
  exportMarkdown,
  exportNdjson,
  exportSqlInserts,
  getCommercialCapabilities,
  getEngineCapabilities,
  getEngineDefaultPort,
  getEngineDisplayName,
  getSnippetsForEngine,
} from "../../packages/shared/dist/index.js";
import {
  RedisAdapter,
  classifyRedisCommandRisk,
} from "../../packages/database/dist/redis.js";
import { buildCreateTableStatement } from "../../packages/database/dist/adapter.js";
import { CoreService } from "../../packages/core/dist/index.js";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const envFile = path.join(root, "docker", ".env");

function parseEnvFile(file) {
  if (!existsSync(file)) return {};
  return Object.fromEntries(
    readFileSync(file, "utf8")
      .split(/\r?\n/)
      .map((line) => line.match(/^\s*([^#=]+)=(.*)$/))
      .filter(Boolean)
      .map((match) => [match[1].trim(), match[2].trim().replace(/^(['"])(.*)\1$/, "$2")]),
  );
}

const dockerEnv = parseEnvFile(envFile);
const host = process.env.REDIS_HOST || "127.0.0.1";
const port = Number(process.env.REDIS_PORT || dockerEnv.REDIS_PORT || 26379);
const password = process.env.REDIS_PASSWORD || dockerEnv.REDIS_PASSWORD || "dbstudio_redis_test";

const runId = randomBytes(5).toString("hex");
const prefix = `dbstudio_it_${runId}`;

function key(name) {
  return `${prefix}:${name}`;
}

async function cleanupKeys(adapter, dbs) {
  for (const db of dbs) {
    let cursor = "0";
    do {
      const scanRes = await adapter.query(`SELECT ${db}\nSCAN ${cursor} MATCH ${prefix}:* COUNT 500`);
      const nextCursor = String(scanRes.rows[0]?.cursor ?? "0");
      const keysToDelete = scanRes.rows
        .map((row) => row.item)
        .filter((item) => typeof item === "string" && item.startsWith(`${prefix}:`));
      if (keysToDelete.length > 0) {
        const quoted = keysToDelete.map((k) => JSON.stringify(k)).join(" ");
        await adapter.query(`SELECT ${db}\nUNLINK ${quoted}`);
      }
      cursor = nextCursor;
    } while (cursor !== "0");
  }
}

const primaryAdapter = new RedisAdapter({ host, port, password, database: "0" });
let report;

try {
  // 1. Authenticated connection, wrong password, missing password, URI, CoreService
  const connInfo = await primaryAdapter.testConnection();
  assert.equal(connInfo.database, "db0");
  assert.match(connInfo.serverVersion, /redis/i);

  const wrongPassAdapter = new RedisAdapter({
    host,
    port,
    password: `${password}-wrong`,
    database: "0",
  });
  try {
    await assert.rejects(
      () => wrongPassAdapter.testConnection(),
      (err) => /WRONGPASS|invalid|auth/i.test(String(err?.message ?? err)),
      "Wrong password must reject with WRONGPASS",
    );
  } finally {
    await wrongPassAdapter.close();
  }

  const noPassAdapter = new RedisAdapter({ host, port, database: "0" });
  try {
    await assert.rejects(
      () => noPassAdapter.testConnection(),
      (err) => /NOAUTH|AUTH/i.test(String(err?.message ?? err)),
      "Missing password must reject with NOAUTH",
    );
  } finally {
    await noPassAdapter.close();
  }

  const uriAdapter = new RedisAdapter({
    uri: `redis://:${encodeURIComponent(password)}@${host}:${port}/0`,
  });
  try {
    const uriInfo = await uriAdapter.testConnection();
    assert.equal(uriInfo.database, "db0");
    assert.match(uriInfo.serverVersion, /redis/i);
  } finally {
    await uriAdapter.close();
  }

  const coreFromEnv = CoreService.fromEnvironment({
    ...process.env,
    DBSTUDIO_DATABASE_TYPE: "redis",
    REDIS_HOST: host,
    REDIS_PORT: String(port),
    REDIS_PASSWORD: password,
    REDIS_DATABASE: "0",
  });
  const envConn = await coreFromEnv.testConnection();
  assert.equal(envConn.database, "db0");
  const envDbs = await coreFromEnv.listDatabases();
  assert.ok(envDbs.includes("db0") && envDbs.includes("db15"), "Expected db0..db15 from listDatabases");

  if (typeof CoreService.fromRedisConfig === "function") {
    const coreFromCfg = CoreService.fromRedisConfig({ host, port, password, database: "0" });
    const cfgConn = await coreFromCfg.testConnection();
    assert.equal(cfgConn.database, "db0");
  }

  // 2. Logical DB switching & db0/db1 isolation
  const schemas = await primaryAdapter.listSchemas();
  assert.ok(schemas.includes("db0") && schemas.includes("db1") && schemas.includes("db15"));

  const isoDb0Key = key("iso_db0");
  const isoDb1Key = key("iso_db1");
  await primaryAdapter.query(`SELECT 0\nSET ${isoDb0Key} "value-in-db0"`);
  await primaryAdapter.query(`SELECT 1\nSET ${isoDb1Key} "value-in-db1"`);

  const foundDb0 = await primaryAdapter.findTable(isoDb0Key, "db0");
  assert.equal(foundDb0?.name, isoDb0Key);
  assert.equal(await primaryAdapter.findTable(isoDb1Key, "db0"), undefined, "db1 key must not appear in db0");

  const foundDb1 = await primaryAdapter.findTable(isoDb1Key, "db1");
  assert.equal(foundDb1?.name, isoDb1Key);
  assert.equal(await primaryAdapter.findTable(isoDb0Key, "db1"), undefined, "db0 key must not appear in db1");

  // 3. Non-blocking SCAN pagination across >100 keys + TYPE/TTL + expired key skip
  const seededKeys = [];
  const setLines = ["SELECT 0"];
  for (let i = 1; i <= 120; i += 1) {
    const k = key(`scan_${String(i).padStart(3, "0")}`);
    seededKeys.push(k);
    setLines.push(`SET ${k} "v${i}"`);
  }
  const ephemeralKey = key("ephemeral_ttl");
  setLines.push(`SET ${ephemeralKey} "gone-soon" PX 80`);
  await primaryAdapter.query(setLines.join("\n"));

  await new Promise((resolve) => setTimeout(resolve, 140));

  const listedDb0 = await primaryAdapter.listTables("db0", { limit: 1000 });
  const listedNames = listedDb0.map((t) => t.name);
  const uniqueListed = new Set(listedNames);
  assert.equal(uniqueListed.size, listedNames.length, "SCAN listing must deduplicate keys across cursor rounds");
  for (const k of seededKeys) {
    assert.ok(uniqueListed.has(k), `Expected SCAN listing to include ${k}`);
  }
  assert.ok(!uniqueListed.has(ephemeralKey), "Expired key must be skipped from table listing");

  // 4. All core data types, metadata inspection, & bounded readTable preview
  const strKey = key("type_str");
  const hashKey = key("type_hash");
  const listKey = key("type_list");
  const setKey = key("type_set");
  const zsetKey = key("type_zset");
  const streamKey = key("type_stream");

  await primaryAdapter.query([
    "SELECT 0",
    `SET ${strKey} "alpha;beta"`,
    `HSET ${hashKey} fieldA "valA" fieldB "valB"`,
    `LPUSH ${listKey} item1 item2 item3`,
    `SADD ${setKey} m1 m2 m3`,
    `ZADD ${zsetKey} 1.5 alpha 2.5 beta`,
    `XADD ${streamKey} * event login user alice`,
    `EXPIRE ${strKey} 120`,
  ].join("\n"));

  const getRes = await primaryAdapter.query(`SELECT 0\nGET ${strKey}`);
  assert.equal(getRes.rows[0]?.result, "alpha;beta");

  const ttlRes = await primaryAdapter.query(`SELECT 0\nTTL ${strKey}`);
  assert.ok(Number(ttlRes.rows[0]?.result) > 0, "EXPIRE/TTL must report positive TTL");

  const hgetallRes = await primaryAdapter.query(`SELECT 0\nHGETALL ${hashKey}`);
  assert.deepEqual(hgetallRes.columns, ["field", "value"]);
  assert.equal(hgetallRes.rows.length, 2);

  const lrangeRes = await primaryAdapter.query(`SELECT 0\nLRANGE ${listKey} 0 -1`);
  assert.equal(lrangeRes.rows.length, 3);

  const smembersRes = await primaryAdapter.query(`SELECT 0\nSMEMBERS ${setKey}`);
  assert.equal(smembersRes.rows.length, 3);

  const zrangeRes = await primaryAdapter.query(`SELECT 0\nZRANGE ${zsetKey} 0 -1 WITHSCORES`);
  assert.deepEqual(zrangeRes.columns, ["member", "score"]);
  assert.equal(zrangeRes.rows.length, 2);

  const xrangeRes = await primaryAdapter.query(`SELECT 0\nXRANGE ${streamKey} - + COUNT 10`);
  assert.equal(xrangeRes.rows.length, 1);

  // Key metadata & bounded preview via DatabaseAdapter contract
  const hashCols = await primaryAdapter.getTableColumns(hashKey, "db0");
  assert.ok(hashCols.length > 0, "getTableColumns must inspect key metadata");
  assert.ok(
    hashCols.some((c) => /type|hash/i.test(`${c.name} ${c.dataType} ${c.defaultValue ?? ""}`)),
    "Key metadata must reflect hash type",
  );

  for (const [k, label] of [
    [strKey, "string"],
    [hashKey, "hash"],
    [listKey, "list"],
    [setKey, "set"],
    [zsetKey, "zset"],
    [streamKey, "stream"],
  ]) {
    const preview = await primaryAdapter.readTable(k, "db0");
    assert.ok(preview.rows.length >= 1, `readTable(${label}) must return at least 1 row`);
  }

  // Passive relational stubs must return empty arrays cleanly
  assert.deepEqual(await primaryAdapter.getTableForeignKeys(hashKey, "db0"), []);
  assert.deepEqual(await primaryAdapter.getTableIndexes(hashKey, "db0"), []);
  assert.deepEqual(await primaryAdapter.listTablePartitions(hashKey, "db0"), []);
  assert.deepEqual(await primaryAdapter.listFunctions("db0"), []);

  // DEL & UNLINK
  await primaryAdapter.query(`SELECT 0\nDEL ${listKey}`);
  assert.equal(Number((await primaryAdapter.query(`EXISTS ${listKey}`)).rows[0]?.result), 0);
  await primaryAdapter.query(`SELECT 0\nUNLINK ${setKey}`);
  assert.equal(Number((await primaryAdapter.query(`EXISTS ${setKey}`)).rows[0]?.result), 0);

  // INFO, DBSIZE, CLIENT LIST
  const infoRes = await primaryAdapter.query("INFO server");
  assert.deepEqual(infoRes.columns, ["section", "key", "value"]);
  assert.ok(infoRes.rows.some((r) => r.key === "redis_version"));

  const dbsizeRes = await primaryAdapter.query("SELECT 0\nDBSIZE");
  assert.ok(Number(dbsizeRes.rows[0]?.result) >= 120);

  const clientListRes = await primaryAdapter.query("CLIENT LIST");
  assert.ok(clientListRes.rows.length >= 1, "CLIENT LIST must return active client rows");

  // 5. Multi-command single-socket batch with comments & quoted strings
  const batchKey = key("batch_socket");
  const batchRes = await primaryAdapter.query([
    "# line-start hash comment",
    "-- sql-style comment",
    "// double-slash comment",
    "SELECT 1",
    `SET ${batchKey} "hello; world #not-a-comment"`,
    `GET ${batchKey}`,
  ].join("\n"));
  assert.equal(batchRes.rows[0]?.result, "hello; world #not-a-comment");
  assert.ok(await primaryAdapter.findTable(batchKey, "db1"), "Batch SELECT 1 must persist on the same socket");
  assert.equal(await primaryAdapter.findTable(batchKey, "db0"), undefined, "Batch key must stay isolated in db1");

  await assert.rejects(
    () => primaryAdapter.query(`SET ${key("unclosed")} "missing end quote`),
    /quote|syntax|unclosed/i,
    "Unclosed quote must reject cleanly",
  );
  await assert.rejects(
    () => primaryAdapter.query(`SUBSCRIBE ${key("chan")}`),
    /blocking|subscribe|stream|unsupported|not supported/i,
    "Interactive blocking command must reject cleanly",
  );

  // 6. Common capability invariants & risk classification
  assert.ok(databaseEngines.includes("redis"));
  assert.equal(getEngineDefaultPort("redis"), 6379);
  assert.equal(getEngineDisplayName("redis"), "Redis");

  const engineCaps = getEngineCapabilities("redis");
  assert.equal(engineCaps.supportsSql, false);
  assert.equal(engineCaps.supportsDsl, true);
  assert.equal(engineCaps.supportsRowEdit, false);
  assert.equal(engineCaps.supportsDdlDesigner, false);
  assert.equal(engineCaps.supportsGisImport, false);
  assert.equal(engineCaps.supportsGisExport, false);
  assert.equal(engineCaps.supportsSpatialIndex, false);
  assert.equal(engineCaps.supportsBackupSql, false);
  assert.equal(engineCaps.supportsSchemaSync, false);
  assert.equal(engineCaps.supportsDataSync, false);
  assert.equal(engineCaps.rowCountMode, "has-more-only");

  const commCaps = getCommercialCapabilities("redis");
  assert.equal(commCaps.explainMode, "none");
  assert.equal(commCaps.supportsManualTx, false);
  assert.equal(commCaps.supportsSessionMonitor, true);
  assert.equal(commCaps.supportsKillQuery, true);
  assert.equal(commCaps.supportsSqlInsertExport, false);
  assert.equal(commCaps.supportsForeignKeys, false);
  assert.equal(commCaps.rbacLevel, "read-only-or-limited");

  const snippets = getSnippetsForEngine("redis");
  assert.ok(snippets.length >= 1 && snippets.some((s) => s.trigger === "rdinfo"));

  assert.throws(
    () => exportSqlInserts("redis", "db0", strKey, getRes),
    /does not support SQL INSERT export/i,
  );
  assert.ok(exportNdjson(hgetallRes).includes("\"field\""));
  assert.ok(exportMarkdown(hgetallRes).includes("| field | value |"));

  assert.throws(
    () => buildCreateTableStatement("redis", "t", [{ name: "c", type: "text" }], "db0"),
    /redis|relational|not supported/i,
  );
  await assert.rejects(() => coreFromEnv.createBackup("db0"), /redis|backup|relational|not supported/i);
  await assert.rejects(() => coreFromEnv.readSchemaSnapshot("db0"), /redis|schema|relational|not supported/i);

  assert.equal(classifyRedisCommandRisk("GET mykey"), "read-only");
  assert.equal(classifyRedisCommandRisk("SCAN 0 MATCH * COUNT 50"), "read-only");
  assert.equal(classifyRedisCommandRisk("SET mykey val"), "write");
  assert.equal(classifyRedisCommandRisk("HSET myhash f v"), "write");
  assert.equal(classifyRedisCommandRisk("DEL mykey"), "destructive");
  assert.equal(classifyRedisCommandRisk("FLUSHDB"), "destructive");
  assert.equal(classifyRedisCommandRisk("CONFIG SET save \"\""), "destructive");

  report = {
    engine: "redis",
    host,
    port,
    serverVersion: connInfo.serverVersion,
    prefix,
    authVerified: { valid: true, wrongPassRejected: true, noAuthRejected: true, uriAuth: true },
    logicalDbIsolation: true,
    scanPaginationKeys: seededKeys.length,
    expiredKeySkipped: true,
    dataTypesVerified: ["string", "hash", "list", "set", "zset", "stream", "expire_ttl", "del_unlink"],
    singleSocketBatchVerified: true,
    commonCapabilitiesVerified: true,
  };
} finally {
  try {
    await cleanupKeys(primaryAdapter, [0, 1]);
  } finally {
    await primaryAdapter.close();
  }
}

process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
