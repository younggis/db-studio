// Requires the project's local MySQL, MariaDB, Oracle and SQL Server test instances.
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { readFileSync } from "node:fs";
import { MariaDbAdapter, MySqlAdapter, OracleAdapter, SqlServerAdapter } from "../../packages/database/dist/index.js";

const env = Object.fromEntries(readFileSync(new URL("../../docker/.env", import.meta.url), "utf8")
  .split(/\r?\n/).map((line) => line.match(/^\s*([^#=]+)=(.*)$/)).filter(Boolean)
  .map(([, key, value]) => [key.trim(), value.trim().replace(/^(['"])(.*)\1$/, "$2")]));
const host = "127.0.0.1";
const mysqlQuery = `WITH RECURSIVE numbers(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM numbers WHERE n < 600)
  SELECT n, REPEAT('x',20000) AS payload, ? AS binding FROM
  (SELECT n FROM numbers UNION ALL SELECT n+600 FROM numbers) x ORDER BY n`;
const scenarios = [
  ...[[MySqlAdapter, "MYSQL", 23306], [MariaDbAdapter, "MARIADB", 23307]].map(([Adapter, prefix, port]) => ({
    name: prefix, adapter: new Adapter({ host, port: Number(env[prefix + "_PORT"] || port),
      user: env[prefix + "_USER"] || "dbstudio", password: env[prefix + "_PASSWORD"],
      database: env[prefix + "_DATABASE"] || "dbstudio_test" }),
    sql: mysqlQuery, cancel: "SELECT SLEEP(8)", invalid: "SELECT FROM", empty: "SELECT 1 AS n WHERE 1=0",
  })),
  { name: "SQL Server", adapter: new SqlServerAdapter({
    server: host, port: Number(env.SQLSERVER_PORT || 21433), user: "sa", password: env.SQLSERVER_SA_PASSWORD,
    database: "dbstudio_test", encrypt: true, trustServerCertificate: true,
  }), sql: `WITH numbers(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM numbers WHERE n < 1200)
    SELECT n, REPLICATE(CAST('x' AS varchar(max)),20000) AS payload, @p1 AS binding
    FROM numbers ORDER BY n OPTION (MAXRECURSION 0)`,
  cancel: "WAITFOR DELAY '00:00:08'; SELECT 1", invalid: "SELECT FROM", empty: "SELECT 1 AS n WHERE 1=0" },
  { name: "Oracle", adapter: new OracleAdapter({
    connectString: `//${host}:${env.ORACLE_PORT || 21521}/${env.ORACLE_SERVICE_NAME || "FREEPDB1"}`,
    user: env.ORACLE_USER || "SYSTEM", password: env.ORACLE_PASSWORD,
  }), sql: `SELECT LEVEL AS "n",
    TO_CLOB(RPAD('x',4000,'x')) || RPAD('x',4000,'x') || RPAD('x',4000,'x') AS "payload",
    :1 AS "binding" FROM dual CONNECT BY LEVEL <= 1200`,
  cancel: "BEGIN DBMS_SESSION.SLEEP(8); END;", invalid: "SELECT FROM dual", empty: 'SELECT 1 AS "n" FROM dual WHERE 1=0' },
];

for (const { name, adapter, sql, cancel, invalid, empty } of scenarios) {
  try {
    const preview = await adapter.query(sql, [42], { preview: true });
    assert.equal(preview.rowCount, 1200, name);
    assert.equal(preview.rows.length, 1000, name);
    assert.equal(preview.preview?.omittedRows, 200, name);
    assert.equal(preview.preview?.omittedCells, 1000, name);
    assert.deepEqual(preview.preview?.omittedFields[0], [0, ["payload"]], name);
    assert.equal(Number(preview.rows[0].binding), 42, name);
    assert.ok(Buffer.byteLength(JSON.stringify(preview)) < 100_000, name);

    let sum = 0;
    const chart = await adapter.query(sql, [42], { rowCollector: {
      fields: ["n"],
      reset() { sum = 0; },
      add(row) { sum += Number(row.n); },
    } });
    assert.equal(sum, 720600, name);
    assert.equal(chart.rowCount, 1200, name);
    assert.equal(chart.rows.length, 0, name);
    assert.deepEqual((await adapter.query(empty, [], { preview: true })).columns, ["n"], name);
    await assert.rejects(adapter.query(invalid, [], { preview: true }), name);

    const controller = new AbortController();
    const started = Date.now();
    const timer = setTimeout(() => controller.abort(), 400);
    try {
      await assert.rejects(adapter.query(cancel, [], { preview: true, signal: controller.signal }), name);
      assert.ok(Date.now() - started < 6000, `${name} cancelled before the server delay ended`);
    } finally { clearTimeout(timer); }

    const target = `dbs_stream_${randomBytes(5).toString("hex")}`;
    await adapter.query(`CREATE TABLE ${target} (n int)`);
    try {
      const write = await adapter.query(`INSERT INTO ${target} (n) VALUES (17)`, [], { preview: true });
      assert.equal(write.rowCount, 1, name);
      const saved = await adapter.query(`SELECT n FROM ${target}`, [], { preview: true });
      assert.equal(saved.rowCount, 1, name);
      assert.equal(Number(Object.values(saved.rows[0])[0]), 17, name);
    } finally { await adapter.query(`DROP TABLE ${target}`); }

    if (name === "SQL Server") {
      const first = await adapter.query("SELECT 7 AS first_value; SELECT 8 AS second_value;", [], { preview: true });
      assert.deepEqual(first.rows, [{ first_value: 7 }]);
    }
    if (name === "Oracle") {
      const smallLob = await adapter.query('SELECT TO_CLOB(:1) AS "payload" FROM dual', ["short"], { preview: true });
      assert.deepEqual(smallLob.rows, [{ payload: "short" }]);
    }
    console.log(`${name}: bounded preview, bindings, full aggregation, writes, errors and cancellation passed`);
  } finally {
    await adapter.close();
  }
}
