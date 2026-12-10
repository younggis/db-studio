import { describe, expect, it } from "vitest";
import { mysqlSslOption } from "./mysql.js";
import { oracleConnectStringWithTls } from "./oracle.js";
import { postgresSslOption } from "./postgres.js";

describe("postgresSslOption", () => {
  it("returns undefined when TLS is disabled", () => {
    expect(postgresSslOption("disable", undefined)).toBeUndefined();
    expect(postgresSslOption(undefined, undefined)).toBeUndefined();
  });

  it("does not verify the server certificate in require mode", () => {
    // This is the mode a self-signed cluster certificate needs.
    const ssl = postgresSslOption("require", undefined) as { rejectUnauthorized: boolean };
    expect(ssl.rejectUnauthorized).toBe(false);
  });

  it("verifies the certificate chain in verify-ca mode", () => {
    const ssl = postgresSslOption("verify-ca", undefined) as { rejectUnauthorized: boolean };
    expect(ssl.rejectUnauthorized).toBe(true);
  });

  it("verifies the certificate chain in verify-full mode", () => {
    const ssl = postgresSslOption("verify-full", undefined) as { rejectUnauthorized: boolean };
    expect(ssl.rejectUnauthorized).toBe(true);
  });

  it("passes the supplied certificate authorities through", () => {
    const ssl = postgresSslOption("verify-ca", [{ pem: "-----BEGIN CERTIFICATE-----A" }]) as {
      rejectUnauthorized: boolean; ca?: string[];
    };
    expect(ssl.ca).toEqual(["-----BEGIN CERTIFICATE-----A"]);
  });

  it("omits the CA list when no authority was supplied", () => {
    const ssl = postgresSslOption("verify-ca", []) as { ca?: string[] };
    expect(ssl.ca).toBeUndefined();
  });
});

describe("mysqlSslOption", () => {
  it("returns no ssl option when TLS is disabled", () => {
    expect(mysqlSslOption({ host: "h", port: 3306, user: "u", tlsMode: "disable" })).toEqual({});
  });

  it("does not verify the server certificate in require mode", () => {
    const ssl = mysqlSslOption({ host: "h", port: 3306, user: "u", tlsMode: "require" }).ssl as {
      rejectUnauthorized: boolean;
    };
    expect(ssl.rejectUnauthorized).toBe(false);
  });

  it("verifies the certificate chain in verify-ca mode", () => {
    const ssl = mysqlSslOption({ host: "h", port: 3306, user: "u", tlsMode: "verify-ca" }).ssl as {
      rejectUnauthorized: boolean;
    };
    expect(ssl.rejectUnauthorized).toBe(true);
  });
});

describe("oracleConnectStringWithTls", () => {
  const base = { user: "u", password: "p", connectString: "//host:1521/SERVICE" };

  it("keeps the connect string unchanged when TLS is disabled", () => {
    expect(oracleConnectStringWithTls({ ...base, tlsMode: "disable" })).toBe("//host:1521/SERVICE");
  });

  it("switches the descriptor to tcps", () => {
    expect(oracleConnectStringWithTls({ ...base, tlsMode: "require" }))
      .toBe("tcps://host:1521/SERVICE?SSL_SERVER_DN_MATCH=false");
  });

  it("enables the host name check in verify-full mode", () => {
    expect(oracleConnectStringWithTls({ ...base, tlsMode: "verify-full" }))
      .toBe("tcps://host:1521/SERVICE?SSL_SERVER_DN_MATCH=true");
  });

  it("keeps existing query parameters", () => {
    expect(oracleConnectStringWithTls({
      ...base,
      connectString: "//host:1521/SERVICE?retry_count=2",
      tlsMode: "verify-full",
    })).toContain("retry_count=2");
  });

  it("does not leave a tcp protocol behind", () => {
    const result = oracleConnectStringWithTls({ ...base, connectString: "tcp://host:1521/SERVICE", tlsMode: "require" });
    expect(result).toBe("tcps://host:1521/SERVICE?SSL_SERVER_DN_MATCH=false");
  });

  it("keeps an explicit tcps scheme", () => {
    expect(oracleConnectStringWithTls({ ...base, connectString: "tcps://host:1521/SERVICE", tlsMode: "require" }))
      .toBe("tcps://host:1521/SERVICE?SSL_SERVER_DN_MATCH=false");
  });
});
