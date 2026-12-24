import { expect, it } from "vitest";
import { diagnoseDatabaseConnectionError, diagnoseMongoConnectionError, formatMongoUriValidationError, parseMongoUri } from "./connection-diagnostics.js";

it("uses driver validation and omits credentials and query options", () => {
  expect(parseMongoUri("mongodb://alice:p%40ss@[::1]:27018,h:27019/mydb?authSource=admin")).toEqual({
    protocol: "mongodb:", hostList: "[::1]:27018,h:27019", database: "mydb",
  });
  expect(parseMongoUri("mongodb+srv://cluster.example.com/?retryWrites=true")).toEqual({
    protocol: "mongodb+srv:", hostList: "cluster.example.com", database: undefined,
  });
});

it("does not surface invalid URI contents or driver credentials", () => {
  expect(() => parseMongoUri("mysql://alice:secret@test")).toThrow(/mongodb:/);
  expect(() => parseMongoUri("mongodb://alice:secret@localhost:99999/db")).toThrow(/URI/);
  expect(formatMongoUriValidationError(new Error("secret"))).not.toContain("secret");
  expect(diagnoseMongoConnectionError(new Error("authentication failed secret"), "mongodb://user:secret@host/db")).toMatch(/^MongoDB · 认证失败[^a-z]+$/);
});

it("classifies nested errors", () => {
  const cause = { code: "ECONNREFUSED" };
  expect(diagnoseDatabaseConnectionError(new Error("failed", { cause }), { engine: "postgres" })).toContain("连接被拒绝");
});
