import { describe, expect, it } from "vitest";
import { describeTestFailure, draftProfile, normalizeTlsValues } from "./ConnectionFormModal";
import { initialConnectionValues } from "./connection-form-values";
import type { ConnectionValues } from "./ConnectionFormModal";

// B16 / B19 / B20: smart connection test diagnostics, TLS normalization and draft sanitization.
describe("connection form helpers (B16/B19/B20)", () => {
  it("diagnoses empty and full-width passwords (B19)", () => {
    expect(describeTestFailure("password authentication failed for user \"dbstudio\"", ""))
      .toContain("没有提交密码");
    const fullWidth = describeTestFailure("password authentication failed", "１２３４５");
    expect(fullWidth).toContain("5 个字符");
    expect(fullWidth).toContain("5 个非 ASCII 字符");
  });

  it("diagnoses TLS handshake failures (B16/B19)", () => {
    const msg = describeTestFailure("ssl_choose_client_version: unsupported protocol", "secret", "postgres");
    expect(msg).toContain("TLS 握手");
    expect(msg).toContain("TLS 1.2");
  });

  it("passes through unrelated errors without fabricating password advice (B19)", () => {
    expect(describeTestFailure("Connection refused", "secret")).toBe("Connection refused");
    expect(describeTestFailure("", "secret")).toBe("连接失败");
  });

  it("strips view-only metadata from drafts before IPC save (B20)", () => {
    const values = {
      ...initialConnectionValues(),
      id: "c1", name: "Test", host: "127.0.0.1", port: 3306, engine: "mariadb",
      hasPassword: true, hasUri: false,
    } as unknown as ConnectionValues;
    const draft = draftProfile(values);
    expect(draft).toMatchObject({ id: "c1", name: "Test", engine: "mariadb", port: 3306 });
    expect("hasPassword" in draft).toBe(false);
    expect("hasUri" in draft).toBe(false);
  });

  it("drops empty CA entries and clears superseded ssl flag (B16)", () => {
    const values: ConnectionValues = {
      ...initialConnectionValues(),
      engine: "postgres",
      ssl: true,
      tlsMode: "verify-ca",
      tlsCaCertificates: [{ pem: "  \n ", label: "empty" }, { pem: "-----BEGIN CERTIFICATE-----\nA\n-----END CERTIFICATE-----", label: "ca" }],
    };
    const normalized = normalizeTlsValues(values);
    expect(normalized.tlsMode).toBe("verify-ca");
    expect(normalized.ssl).toBeUndefined();
    expect(normalized.tlsCaCertificates).toHaveLength(1);
    expect(normalized.tlsCaCertificates?.[0]?.label).toBe("ca");
  });
});
