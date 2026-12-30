import { describe, expect, it } from "vitest";
import { getEngineDefaultPort } from "@db-studio/shared";
import { initialConnectionValues } from "./connection-form-values";
import type { ConnectionSummary } from "./ConnectionFormModal";

// Covers B06/B07/B08/B16/B17 (connection form defaults, edit backfill, engine ports, TLS/SSH).
describe("connection form values (B06/B07/B08/B16/B17)", () => {
  it("seeds new PostgreSQL connection defaults (B06)", () => {
    const v = initialConnectionValues();
    expect(v).toMatchObject({
      name: "本地 PostgreSQL",
      engine: "postgres",
      host: "127.0.0.1",
      port: 5432,
      database: "postgres",
      user: "postgres",
      password: "",
      tlsMode: "disable",
    });
    expect(v.ssh).toMatchObject({ enabled: false, port: 22, authentication: "password", password: "" });
  });

  it("keeps canonical engine default ports including MariaDB 3306 (B08)", () => {
    expect(getEngineDefaultPort("mariadb")).toBe(3306);
    expect(getEngineDefaultPort("mysql")).toBe(3306);
    expect(getEngineDefaultPort("sqlserver")).toBe(1433);
    expect(getEngineDefaultPort("oracle")).toBe(1521);
    expect(getEngineDefaultPort("mongodb")).toBe(27017);
    expect(getEngineDefaultPort("dm8")).toBe(5236);
    expect(getEngineDefaultPort("redis")).toBe(6379);
    expect(getEngineDefaultPort("neo4j")).toBe(7474);
  });

  it("blanks password/SSH secrets on edit backfill while preserving other fields (B07/B17)", () => {
    const editing: ConnectionSummary = {
      id: "c1", name: "Prod PG", engine: "postgres", host: "10.0.0.5", port: 5432,
      database: "app", user: "app", hasPassword: true, hasUri: false,
      tlsMode: "verify-full",
      ssh: {
        host: "bastion", port: 22, username: "ops",
        authentication: "password", hostFingerprint: "SHA256:abc",
        hasCredentials: true, hasPassphrase: false,
      },
    };
    const v = initialConnectionValues(editing);
    expect(v.host).toBe("10.0.0.5");
    expect(v.tlsMode).toBe("verify-full");
    expect(v.password).toBe("");
    expect(v.ssh).toMatchObject({
      enabled: true, host: "bastion", username: "ops",
      hostFingerprint: "SHA256:abc", password: "", privateKey: "", passphrase: "",
    });
  });

  it("maps legacy ssl boolean onto the closest TLS mode (B16)", () => {
    const base: ConnectionSummary = {
      id: "c2", name: "Legacy SSL", engine: "mysql", host: "127.0.0.1", port: 3306,
      database: "db", user: "u", hasPassword: false, hasUri: false, ssl: true,
    };
    expect(initialConnectionValues(base).tlsMode).toBe("require");
    expect(initialConnectionValues({ ...base, ssl: false }).tlsMode).toBe("disable");
  });
});
