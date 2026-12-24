import { describe, expect, it } from "vitest";
import {
  diagnoseDatabaseConnectionError,
  diagnoseMongoConnectionError,
  formatMongoUriValidationError,
  type TcpProbeResult,
} from "./connection-diagnostics.js";

describe("formatMongoUriValidationError", () => {
  it("explains missing host and unencoded @ characters with an example", () => {
    const message = formatMongoUriValidationError(new Error("MongoDB URI must include at least one host."));
    expect(message).toContain("缺少主机地址");
    expect(message).toContain("%40");
    expect(message).toContain("mongodb://user:password@");
  });

  it("explains mongodb+srv single host constraint", () => {
    const message = formatMongoUriValidationError(new Error("mongodb+srv:// URI must contain exactly one host."));
    expect(message).toContain("mongodb+srv://");
    expect(message).toContain("只能填写一个");
  });
});

describe("diagnoseMongoConnectionError", () => {
  const replicaUri = "mongodb://root:Mondb%402026@10.110.39.199:27017,10.110.39.200:27017,10.110.39.201:27017/ans_platform?authSource=admin&authMechanism=SCRAM-SHA-1&replicaSet=rs0";

  it("reports per-node reachability for partially unreachable replicaSet without leaking credentials", async () => {
    const err = new Error("Server selection timed out after 8000 ms");
    err.name = "MongoServerSelectionError";
    const fakeProbe = async (host: string, port: number): Promise<TcpProbeResult> => {
      if (host === "10.110.39.199") {
        return { host, port, status: "reachable", latencyMs: 10 };
      }
      return { host, port, status: "host_unreachable", latencyMs: 20, code: "EHOSTUNREACH" };
    };

    const output = await diagnoseMongoConnectionError(err, replicaUri, 8_000, fakeProbe);
    expect(output).toContain("部分不可达");
    expect(output).toContain("10.110.39.199:27017  ✓ TCP 可达（10 ms）");
    expect(output).toContain("10.110.39.200:27017  ✗ 路由不可达");
    expect(output).toContain("10.110.39.201:27017  ✗ 路由不可达");
    expect(output).toContain("directConnection=true");
    expect(output).not.toContain("Mondb%402026");
    expect(output).not.toContain("root:");
  });

  it("detects wire version incompatibility from server description", async () => {
    const err = Object.assign(new Error("Server selection timed out after 8000 ms"), {
      name: "MongoServerSelectionError",
      reason: {
        servers: new Map([
          ["10.110.39.199:27017", { type: "Unknown", maxWireVersion: 7, setName: "rs0" }],
        ]),
      },
    });
    const fakeProbe = async (host: string, port: number): Promise<TcpProbeResult> => ({
      host,
      port,
      status: "reachable",
      latencyMs: 5,
    });

    const output = await diagnoseMongoConnectionError(err, replicaUri, 8_000, fakeProbe);
    expect(output).toContain("版本与当前驱动不兼容");
    expect(output).toContain("maxWireVersion = 7");
  });

  it("detects MongoDB authentication failure", async () => {
    const output = await diagnoseMongoConnectionError(new Error("Authentication failed. (code 18)"), replicaUri);
    expect(output).toContain("认证失败");
    expect(output).toContain("authSource");
    expect(output).not.toContain("Mondb%402026");
  });
});

describe("diagnoseDatabaseConnectionError", () => {
  it("classifies PostgreSQL auth failures", async () => {
    const output = await diagnoseDatabaseConnectionError(
      new Error('password authentication failed for user "postgres"'),
      { engine: "postgres", host: "127.0.0.1", port: 5432 },
    );
    expect(output).toContain("PostgreSQL 认证失败");
    expect(output).toContain("pg_hba.conf");
  });

  it("classifies Oracle missing service name", async () => {
    const output = await diagnoseDatabaseConnectionError(
      new Error("ORA-12514: TNS:listener does not currently know of service requested"),
      { engine: "oracle", host: "127.0.0.1", port: 1521 },
    );
    expect(output).toContain("Oracle 目标数据库或服务名不存在");
  });

  it("probes host on network timeout for MySQL", async () => {
    const fakeProbe = async (host: string, port: number): Promise<TcpProbeResult> => ({
      host,
      port,
      status: "refused",
      latencyMs: 3,
      code: "ECONNREFUSED",
    });
    const output = await diagnoseDatabaseConnectionError(
      new Error("connect ETIMEDOUT 10.0.0.10:3306"),
      { engine: "mysql", host: "10.0.0.10", port: 3306 },
      fakeProbe,
    );
    expect(output).toContain("MySQL 连接超时");
    expect(output).toContain("10.0.0.10:3306  ✗ 端口拒绝连接");
  });
});
