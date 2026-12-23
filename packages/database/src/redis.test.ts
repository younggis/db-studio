import { createServer, type Server, type Socket } from "node:net";
import { once } from "node:events";
import { afterEach, describe, expect, it } from "vitest";
import { buildCreateTableStatement, buildTableUpdateStatements } from "./adapter.js";
import {
  RedisAdapter,
  RespIncrementalDecoder,
  buildRedisPreviewCommand,
  classifyRedisCommandRisk,
  encodeRespCommand,
  normalizeRedisReply,
  redisConfigFromEnvironment,
  resolveRedisConfig,
  splitRedisCommands,
} from "./redis.js";

function encodeRespReply(value: unknown): Buffer {
  if (value === null) return Buffer.from("$-1\r\n", "ascii");
  if (typeof value === "number") return Buffer.from(`:${value}\r\n`, "ascii");
  if (typeof value === "string") {
    const buf = Buffer.from(value, "utf8");
    return Buffer.concat([Buffer.from(`$${buf.length}\r\n`, "ascii"), buf, Buffer.from("\r\n", "ascii")]);
  }
  if (Array.isArray(value)) {
    return Buffer.concat([
      Buffer.from(`*${value.length}\r\n`, "ascii"),
      ...value.map((item) => encodeRespReply(item)),
    ]);
  }
  if (value && typeof value === "object" && "simple" in value) {
    return Buffer.from(`+${String((value as { simple: string }).simple)}\r\n`, "utf8");
  }
  if (value && typeof value === "object" && "error" in value) {
    return Buffer.from(`-${String((value as { error: string }).error)}\r\n`, "utf8");
  }
  throw new Error(`Unsupported mock reply value: ${String(value)}`);
}

async function startMockRedisServer(
  onCommand: (args: string[], socket: Socket, state: { db: number }) => Buffer | Promise<Buffer> | void,
): Promise<{ server: Server; port: number }> {
  const server = createServer((socket) => {
    const decoder = new RespIncrementalDecoder();
    const state = { db: 0 };
    socket.on("data", async (chunk: Buffer) => {
      const frames = decoder.push(chunk);
      for (const frame of frames) {
        if (frame.type !== "array" || !frame.value) continue;
        const args = frame.value.map((item) =>
          item.type === "bulk" && item.value ? item.value.toString("utf8") : "",
        );
        const reply = await onCommand(args, socket, state);
        if (reply && !socket.destroyed) {
          socket.write(reply);
        }
      }
    });
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const addr = server.address();
  if (!addr || typeof addr === "string") throw new Error("Failed to bind mock Redis server.");
  return { server, port: addr.port };
}

describe("RESP2 incremental codec", () => {
  it("handles 1-byte fragmented reads, embedded CRLF, empty bulk, null, and arrays", () => {
    const payload = Buffer.concat([
      Buffer.from("+PONG\r\n", "ascii"),
      Buffer.from("-ERR bad key\r\n", "ascii"),
      Buffer.from(":42\r\n", "ascii"),
      Buffer.from("$0\r\n\r\n", "ascii"),
      Buffer.from("$-1\r\n", "ascii"),
      Buffer.from("*0\r\n", "ascii"),
      Buffer.from("*-1\r\n", "ascii"),
      Buffer.from("$14\r\nline1\r\nline2\r\n\r\n", "utf8"),
      Buffer.from("*2\r\n$1\r\na\r\n:9\r\n", "ascii"),
    ]);

    const decoder = new RespIncrementalDecoder();
    const decoded = [];
    for (let i = 0; i < payload.length; i += 1) {
      decoded.push(...decoder.push(payload.subarray(i, i + 1)));
    }
    expect(decoder.hasPendingBytes()).toBe(false);
    expect(decoded).toHaveLength(9);
    expect(decoded[0]).toEqual({ type: "simple", value: "PONG" });
    expect(decoded[1]).toEqual({ type: "error", message: "ERR bad key" });
    expect(decoded[2]).toEqual({ type: "integer", value: 42 });
    expect(decoded[3]).toEqual({ type: "bulk", value: Buffer.alloc(0) });
    expect(decoded[4]).toEqual({ type: "bulk", value: null });
    expect(decoded[5]).toEqual({ type: "array", value: [] });
    expect(decoded[6]).toEqual({ type: "array", value: null });
    expect(decoded[7]).toEqual({ type: "bulk", value: Buffer.from("line1\r\nline2\r\n", "utf8") });
    expect(decoded[8]).toEqual({
      type: "array",
      value: [
        { type: "bulk", value: Buffer.from("a") },
        { type: "integer", value: 9 },
      ],
    });
  });

  it("enforces max RESP2 nesting depth of 64", () => {
    const tooDeep = Buffer.from("*1\r\n".repeat(66) + ":1\r\n", "ascii");
    const decoder = new RespIncrementalDecoder();
    expect(() => decoder.push(tooDeep)).toThrow(/nesting depth/i);
  });

  it("encodes multibulk commands with UTF-8 byte lengths", () => {
    const buf = encodeRespCommand(["SET", "键", "值"]);
    expect(buf.toString("utf8")).toBe("*3\r\n$3\r\nSET\r\n$3\r\n键\r\n$3\r\n值\r\n");
  });
});

describe("URI & config resolution", () => {
  it("decodes percent-encoded credentials and keeps empty username undefined", () => {
    const resolved = resolveRedisConfig({
      uri: "redis://:p%40ss%3A123@127.0.0.1:6380/4",
    });
    expect(resolved.host).toBe("127.0.0.1");
    expect(resolved.port).toBe(6380);
    expect(resolved.user).toBeUndefined();
    expect(resolved.password).toBe("p@ss:123");
    expect(resolved.databaseIndex).toBe(4);
    expect(resolved.tlsMode).toBe("disable");
  });

  it("enables TLS for rediss:// unless a stricter mode is explicitly set", () => {
    const defaultTls = resolveRedisConfig({ uri: "rediss://acl%20user:pw@redis.local/db2" });
    expect(defaultTls.user).toBe("acl user");
    expect(defaultTls.password).toBe("pw");
    expect(defaultTls.databaseIndex).toBe(2);
    expect(defaultTls.tlsMode).toBe("require");

    const strictTls = resolveRedisConfig({
      uri: "rediss://redis.local",
      tlsMode: "verify-full",
    });
    expect(strictTls.tlsMode).toBe("verify-full");
  });

  it("reads redisConfigFromEnvironment", () => {
    const cfg = redisConfigFromEnvironment({
      REDIS_HOST: "10.0.0.5",
      REDIS_PORT: "26379",
      REDIS_PASSWORD: "secret",
      REDIS_DATABASE: "db3",
    });
    expect(cfg).toEqual({
      host: "10.0.0.5",
      port: 26379,
      user: undefined,
      password: "secret",
      database: "db3",
    });
  });
});

describe("splitRedisCommands", () => {
  it("splits CRLF/LF commands, skips line-start comments, preserves inline flags and quotes", () => {
    const cmds = splitRedisCommands([
      "# comment at start",
      "   -- indented sql comment",
      "  // indented slash comment",
      "",
      "SET k1 \"hello; #world\\nline2\\x21\\0end\"",
      "HGET k2 --flag #tag",
      "SET 'k\\'3' ''",
    ].join("\r\n"));

    expect(cmds).toEqual([
      ["SET", "k1", "hello; #world\nline2!\u0000end"],
      ["HGET", "k2", "--flag", "#tag"],
      ["SET", "k'3", ""],
    ]);
  });

  it("rejects unclosed quotes", () => {
    expect(() => splitRedisCommands('SET k "unclosed')).toThrow(/unclosed quote/i);
    expect(() => splitRedisCommands("SET k 'unclosed")).toThrow(/unclosed quote/i);
  });
});

describe("normalizeRedisReply", () => {
  it("maps INFO, SCAN (empty & non-empty), HGETALL, ZRANGE WITHSCORES, CLIENT LIST, XRANGE", () => {
    const now = Date.now();
    const info = normalizeRedisReply(
      ["INFO", "server"],
      { type: "bulk", value: Buffer.from("# Server\r\nredis_version:7.2.4\r\n# Clients\r\nconnected_clients:3\r\n") },
      100,
      now,
    );
    expect(info.columns).toEqual(["section", "key", "value"]);
    expect(info.rows).toEqual([
      { section: "Server", key: "redis_version", value: "7.2.4" },
      { section: "Clients", key: "connected_clients", value: "3" },
    ]);

    const emptyScan = normalizeRedisReply(
      ["SCAN", "0"],
      { type: "array", value: [{ type: "bulk", value: Buffer.from("42") }, { type: "array", value: [] }] },
      100,
      now,
    );
    expect(emptyScan.columns).toEqual(["cursor", "item"]);
    expect(emptyScan.rows).toEqual([{ cursor: "42", item: null }]);

    const hgetall = normalizeRedisReply(
      ["HGETALL", "h"],
      {
        type: "array",
        value: [
          { type: "bulk", value: Buffer.from("f1") },
          { type: "bulk", value: Buffer.from("v1") },
        ],
      },
      100,
      now,
    );
    expect(hgetall.columns).toEqual(["field", "value"]);
    expect(hgetall.rows).toEqual([{ field: "f1", value: "v1" }]);

    const zrange = normalizeRedisReply(
      ["ZRANGE", "z", "0", "-1", "WITHSCORES"],
      {
        type: "array",
        value: [
          { type: "bulk", value: Buffer.from("alice") },
          { type: "bulk", value: Buffer.from("12.5") },
        ],
      },
      100,
      now,
    );
    expect(zrange.columns).toEqual(["member", "score"]);
    expect(zrange.rows).toEqual([{ member: "alice", score: "12.5" }]);

    const clients = normalizeRedisReply(
      ["CLIENT", "LIST"],
      { type: "bulk", value: Buffer.from("id=7 addr=127.0.0.1:5000 user=default db=0 cmd=client age=10 idle=0\n") },
      100,
      now,
    );
    expect(clients.columns).toEqual(["id", "addr", "user", "db", "cmd", "age", "idle"]);
    expect(clients.rows[0]).toMatchObject({ id: "7", user: "default", cmd: "client" });

    const xrange = normalizeRedisReply(
      ["XRANGE", "s", "-", "+"],
      {
        type: "array",
        value: [
          {
            type: "array",
            value: [
              { type: "bulk", value: Buffer.from("1700-0") },
              {
                type: "array",
                value: [
                  { type: "bulk", value: Buffer.from("action") },
                  { type: "bulk", value: Buffer.from("login") },
                ],
              },
            ],
          },
        ],
      },
      100,
      now,
    );
    expect(xrange.columns).toEqual(["id", "fields"]);
    expect(xrange.rows).toEqual([{ id: "1700-0", fields: '{"action":"login"}' }]);
  });

  it("raises a clear diagnostic on Redis Cluster MOVED/ASK redirects", () => {
    expect(() =>
      normalizeRedisReply(["GET", "k"], { type: "error", message: "MOVED 3999 127.0.0.1:6381" }, 100, Date.now()),
    ).toThrow(/cluster redirect/i);
  });
});

describe("classifyRedisCommandRisk & preview command", () => {
  it("classifies read-only, write, and destructive Redis commands accurately", () => {
    expect(classifyRedisCommandRisk("GET key")).toBe("read-only");
    expect(classifyRedisCommandRisk("# comment\nSCAN 0 MATCH * COUNT 50\nCONFIG GET databases")).toBe("read-only");
    expect(classifyRedisCommandRisk("CLIENT LIST")).toBe("read-only");
    expect(classifyRedisCommandRisk("EVAL_RO \"return 1\" 0")).toBe("read-only");
    expect(classifyRedisCommandRisk("EVALSHA_RO deadbeef 0")).toBe("read-only");
    expect(classifyRedisCommandRisk("FCALL_RO myfn 0")).toBe("read-only");
    expect(classifyRedisCommandRisk("PFCOUNT hll")).toBe("read-only");
    expect(classifyRedisCommandRisk("GEOPOS geo m1")).toBe("read-only");
    expect(classifyRedisCommandRisk("GEODIST geo m1 m2 km")).toBe("read-only");
    expect(classifyRedisCommandRisk("GEOHASH geo m1")).toBe("read-only");
    expect(classifyRedisCommandRisk("GEOSEARCH geo FROMLONLAT 0 0 BYRADIUS 10 km")).toBe("read-only");
    expect(classifyRedisCommandRisk("BITCOUNT bits")).toBe("read-only");
    expect(classifyRedisCommandRisk("BITPOS bits 1")).toBe("read-only");
    expect(classifyRedisCommandRisk("GETBIT bits 0")).toBe("read-only");
    expect(classifyRedisCommandRisk("HELLO 2")).toBe("read-only");
    expect(classifyRedisCommandRisk("ROLE")).toBe("read-only");
    expect(classifyRedisCommandRisk("READONLY")).toBe("read-only");
    expect(classifyRedisCommandRisk("GET key\nSET key val")).toBe("write");
    expect(classifyRedisCommandRisk("EXPIRE key 60")).toBe("write");
    expect(classifyRedisCommandRisk("SET key val\nDEL key")).toBe("destructive");
    expect(classifyRedisCommandRisk("FLUSHDB")).toBe("destructive");
    expect(classifyRedisCommandRisk("CONFIG SET save \"\"")).toBe("destructive");
    expect(classifyRedisCommandRisk("CLIENT KILL ID 1")).toBe("destructive");
  });

  it("builds bounded type-aware preview commands", () => {
    expect(buildRedisPreviewCommand("user:1", "string", 100)).toBe("GET user:1");
    expect(buildRedisPreviewCommand("user:hash", "hash", 50)).toBe("HSCAN user:hash 0 COUNT 50");
    expect(buildRedisPreviewCommand("my list", "list", 25)).toBe('LRANGE "my list" 0 24');
    expect(buildRedisPreviewCommand("my:set", "set", 40)).toBe("SSCAN my:set 0 COUNT 40");
    expect(buildRedisPreviewCommand("my:zset", "zset", 10)).toBe("ZRANGE my:zset 0 9 WITHSCORES");
    expect(buildRedisPreviewCommand("my:stream", "stream", 15)).toBe("XRANGE my:stream - + COUNT 15");
  });
});

describe("RedisAdapter relational guards", () => {
  it("rejects relational table creation and row updates for redis", () => {
    expect(() => buildCreateTableStatement("redis", "k", [{ name: "c", type: "text" }], "db0")).toThrow(/redis/i);
    expect(() =>
      buildTableUpdateStatements("redis", "db0", "k", [{
        name: "id",
        dataType: "string",
        nullable: false,
        defaultValue: null,
        primaryKey: true,
        ordinalPosition: 1,
      }], [{ primaryKeyValues: { id: "1" }, values: { id: "2" } }]),
    ).toThrow(/redis/i);
  });
});

describe("RedisAdapter loopback TCP mock server", () => {
  let activeServer: Server | undefined;
  let activeAdapter: RedisAdapter | undefined;

  afterEach(async () => {
    if (activeAdapter) {
      await activeAdapter.close();
      activeAdapter = undefined;
    }
    if (activeServer?.listening) {
      activeServer.close();
      await once(activeServer, "close");
      activeServer = undefined;
    }
  });

  it("authenticates legacy 1-arg AUTH from empty-username URI, persists SELECT in batch, and deduplicates SCAN", async () => {
    const authCalls: string[][] = [];
    const scanCalls: string[] = [];
    const mock = await startMockRedisServer((args, _socket, state) => {
      const cmd = args[0]!.toUpperCase();
      if (cmd === "AUTH") {
        authCalls.push(args);
        return encodeRespReply({ simple: "OK" });
      }
      if (cmd === "SELECT") {
        state.db = Number(args[1] ?? "0");
        return encodeRespReply({ simple: "OK" });
      }
      if (cmd === "PING") return encodeRespReply({ simple: "PONG" });
      if (cmd === "INFO") {
        if (args[1] === "server") return encodeRespReply("# Server\r\nredis_version:7.2.4\r\n");
        return encodeRespReply("# Keyspace\r\ndb0:keys=2,expires=0\r\n");
      }
      if (cmd === "CONFIG" && args[1]?.toUpperCase() === "GET") {
        return encodeRespReply({ error: "ERR unknown command 'CONFIG'" });
      }
      if (cmd === "SCAN") {
        scanCalls.push(args[1]!);
        if (args[1] === "0") {
          return encodeRespReply(["1", ["dup_key", "live_hash", "expired_key"]]);
        }
        return encodeRespReply(["0", ["dup_key", "live_str"]]);
      }
      if (cmd === "TYPE") {
        const key = args[1]!;
        if (key === "expired_key") return encodeRespReply({ simple: "none" });
        if (key === "live_hash") return encodeRespReply({ simple: "hash" });
        return encodeRespReply({ simple: "string" });
      }
      if (cmd === "TTL") return encodeRespReply(120);
      if (cmd === "OBJECT") return encodeRespReply("listpack");
      if (cmd === "HLEN") return encodeRespReply(2);
      if (cmd === "HSCAN") return encodeRespReply(["0", ["f1", "v1", "f2", "v2"]]);
      if (cmd === "GET") return encodeRespReply(`db${state.db}:${args[1]}`);
      if (cmd === "SET") return encodeRespReply({ simple: "OK" });
      return encodeRespReply({ simple: "OK" });
    });
    activeServer = mock.server;

    activeAdapter = new RedisAdapter({
      uri: `redis://:my%40secret@127.0.0.1:${mock.port}/2`,
    });

    const testInfo = await activeAdapter.testConnection();
    expect(testInfo.database).toBe("db2");
    expect(testInfo.serverVersion).toBe("Redis 7.2.4");
    expect(authCalls).toEqual([["AUTH", "my@secret"]]);

    // Fallback when CONFIG GET databases fails
    const dbs = await activeAdapter.listDatabases();
    expect(dbs).toHaveLength(16);
    expect(dbs[0]).toBe("db0");
    expect(dbs[15]).toBe("db15");

    // Batch keeps SELECT 1 across lines on single socket
    const batchResult = await activeAdapter.query("SELECT 1\nSET myk val\nGET myk");
    expect(batchResult.rows).toEqual([{ result: "db1:myk" }]);

    // SCAN deduplicates dup_key and skips expired_key
    const tables = await activeAdapter.listTables("db0");
    expect(scanCalls).toEqual(["0", "1"]);
    expect(tables).toEqual([
      { schema: "db0", name: "dup_key", type: "table", comment: "type=string" },
      { schema: "db0", name: "live_hash", type: "table", comment: "type=hash" },
      { schema: "db0", name: "live_str", type: "table", comment: "type=string" },
    ]);

    // Key metadata + HSCAN sample fields
    const cols = await activeAdapter.getTableColumns("live_hash", "db0");
    expect(cols.map((c) => c.name)).toEqual(["key", "type", "ttl_seconds", "length", "encoding", "field:f1", "field:f2"]);
    expect(cols[1]?.defaultValue).toBe("hash");
    expect(cols[2]?.defaultValue).toBe("120");
    expect(cols[3]?.defaultValue).toBe("2");

    // Bounded preview
    const preview = await activeAdapter.readTable("live_hash", "db0");
    expect(preview.columns).toEqual(["cursor", "field", "value"]);
    expect(preview.rows).toEqual([
      { cursor: "0", field: "f1", value: "v1" },
      { cursor: "0", field: "f2", value: "v2" },
    ]);

    // Passive relational stubs
    expect(await activeAdapter.getTableForeignKeys("live_hash", "db0")).toEqual([]);
    expect(await activeAdapter.getTableIndexes("live_hash", "db0")).toEqual([]);
    expect(await activeAdapter.listTablePartitions("live_hash", "db0")).toEqual([]);
    expect(await activeAdapter.listFunctions("db0")).toEqual([]);

    // Blocking & Cluster error diagnostics
    await expect(activeAdapter.query("SUBSCRIBE ch")).rejects.toThrow(/blocking|not supported/i);
    await expect(activeAdapter.query("WAIT 1 0")).rejects.toThrow(/blocking|not supported/i);
  });

  it("resets SELECT back to adapter default database after successful and mid-batch-failing queries", async () => {
    const stores = new Map<number, Map<string, string>>([
      [0, new Map()],
      [1, new Map()],
    ]);
    const getDbCalls: Array<{ db: number; key: string }> = [];
    const mock = await startMockRedisServer((args, _socket, state) => {
      const cmd = args[0]!.toUpperCase();
      if (cmd === "SELECT") {
        state.db = Number(args[1] ?? "0");
        return encodeRespReply({ simple: "OK" });
      }
      if (cmd === "SET") {
        const dbMap = stores.get(state.db) ?? new Map<string, string>();
        stores.set(state.db, dbMap);
        dbMap.set(args[1]!, args[2]!);
        return encodeRespReply({ simple: "OK" });
      }
      if (cmd === "GET") {
        getDbCalls.push({ db: state.db, key: args[1]! });
        return encodeRespReply(stores.get(state.db)?.get(args[1]!) ?? null);
      }
      if (cmd === "BOOM") {
        return encodeRespReply({ error: "ERR simulated mid-batch failure" });
      }
      return encodeRespReply({ simple: "OK" });
    });
    activeServer = mock.server;

    activeAdapter = new RedisAdapter({
      host: "127.0.0.1",
      port: mock.port,
      database: "0",
    });

    await activeAdapter.query('SELECT 1\nSET k_iso "in_db1"');
    const afterSuccess = await activeAdapter.query("GET k_iso");
    expect(afterSuccess.rows).toEqual([{ result: null }]);
    expect(getDbCalls.at(-1)).toEqual({ db: 0, key: "k_iso" });

    await expect(activeAdapter.query('SELECT 1\nSET k_iso2 "in_db1"\nBOOM')).rejects.toThrow(
      /simulated mid-batch failure/i,
    );
    const afterFailure = await activeAdapter.query("GET k_iso2");
    expect(afterFailure.rows).toEqual([{ result: null }]);
    expect(getDbCalls.at(-1)).toEqual({ db: 0, key: "k_iso2" });
  });

  it("supports AbortSignal cancellation and command timeout", async () => {
    const mock = await startMockRedisServer((args) => {
      if (args[0]?.toUpperCase() === "PING") return encodeRespReply({ simple: "PONG" });
      // Intentionally do not reply to GET to simulate stall
    });
    activeServer = mock.server;

    activeAdapter = new RedisAdapter({
      host: "127.0.0.1",
      port: mock.port,
      commandTimeoutMs: 120,
    });

    const controller = new AbortController();
    setTimeout(() => controller.abort(), 30);
    await expect(activeAdapter.query("GET stalled", [], { signal: controller.signal })).rejects.toThrow(/cancelled/i);

    await expect(activeAdapter.query("GET stalled_timeout")).rejects.toThrow(/timed out/i);
  });
});
