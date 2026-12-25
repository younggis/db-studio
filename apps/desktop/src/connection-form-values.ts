import { isCollectionEngine } from "./collection-browser";
import type { ConnectionSummary, ConnectionValues } from "./ConnectionFormModal";

export function initialConnectionValues(editingConnection?: ConnectionSummary): ConnectionValues {
  if (!editingConnection) {
    return {
      name: "本地 PostgreSQL", engine: "postgres", host: "127.0.0.1", port: 5432,
      database: "postgres", user: "postgres", password: "", ssl: false,
      // Plaintext by default: the local default connection has no TLS server.
      tlsMode: "disable",
      encrypt: false, trustServerCertificate: true,
      ssh: { enabled: false, port: 22, authentication: "password", password: "", privateKey: "", passphrase: "" },
    };
  }

  return {
    ...editingConnection,
    password: "",
    // Profiles saved before the TLS mode existed only carry the `ssl`
    // boolean. Map it onto the closest TLS mode so an existing connection
    // keeps working: `ssl: true` meant "encrypt, do not verify", which is
    // exactly the `require` mode.
    tlsMode: editingConnection.tlsMode ?? (editingConnection.ssl ? "require" : "disable"),
    ssl: editingConnection.engine === "tdengine" || editingConnection.engine === "neo4j" || isCollectionEngine(editingConnection.engine) ? editingConnection.ssl ?? editingConnection.tlsMode === "verify-full" : undefined,
    ssh: editingConnection.ssh ? {
      enabled: true,
      host: editingConnection.ssh.host,
      port: editingConnection.ssh.port,
      username: editingConnection.ssh.username,
      authentication: editingConnection.ssh.authentication,
      hostFingerprint: editingConnection.ssh.hostFingerprint,
      password: "",
      privateKey: "",
      passphrase: "",
    } : { enabled: false, port: 22, authentication: "password", password: "", privateKey: "", passphrase: "" },
  };
}
