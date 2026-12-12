import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { CoreService } from "../../packages/core/dist/index.js";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const envPath = path.join(root, "docker", ".env");

function parseEnvFile(file) {
  if (!existsSync(file)) return {};
  return Object.fromEntries(readFileSync(file, "utf8").split(/\r?\n/)
    .map((line) => line.match(/^\s*([^#=]+)=(.*)$/))
    .filter(Boolean)
    .map((match) => [match[1].trim(), match[2].trim().replace(/^(["'])(.*)\1$/, "$2")]));
}

function required(env, name) {
  const value = env[name];
  assert.ok(value, `Set ${name} in docker/.env for the isolated database test service.`);
  return value;
}

const env = parseEnvFile(envPath);
export const services = {
  postgres: CoreService.fromPostgresConfig({
    host: "127.0.0.1", port: Number(env.DBSTUDIO_POSTGIS_PORT || 25432),
    database: required(env, "DBSTUDIO_PG_DATABASE"), user: required(env, "DBSTUDIO_PG_USER"),
    password: required(env, "DBSTUDIO_PG_PASSWORD"), ssl: false, connectionTimeoutMillis: 8_000,
  }),
  mysql: CoreService.fromMySqlConfig({
    host: env.MYSQL_HOST || "127.0.0.1", port: Number(env.MYSQL_PORT || 23306),
    database: required(env, "MYSQL_DATABASE"), user: required(env, "MYSQL_USER"),
    password: required(env, "MYSQL_PASSWORD"), connectTimeout: 8_000,
  }),
  mariadb: CoreService.fromMariaDbConfig({
    host: env.MARIADB_HOST || "127.0.0.1", port: Number(env.MARIADB_PORT || 23307),
    database: required(env, "MARIADB_DATABASE"), user: required(env, "MARIADB_USER"),
    password: required(env, "MARIADB_PASSWORD"), connectTimeout: 8_000,
  }),
  sqlserver: CoreService.fromSqlServerConfig({
    server: "127.0.0.1", port: Number(env.SQLSERVER_PORT || 21433), database: "dbstudio_test",
    user: "sa", password: required(env, "SQLSERVER_SA_PASSWORD"), encrypt: true,
    trustServerCertificate: true, connectionTimeout: 15_000, requestTimeout: 30_000,
  }),
  oracle: CoreService.fromOracleConfig({
    user: (env.ORACLE_USER || "SYSTEM").toUpperCase(), password: required(env, "ORACLE_PASSWORD"),
    connectString: `//127.0.0.1:${Number(env.ORACLE_PORT || 21521)}/${env.ORACLE_SERVICE_NAME || "FREEPDB1"}`,
    connectTimeout: 15, callTimeout: 30_000,
  }),
  sqlite: CoreService.fromSqliteConfig({ path: ":memory:" }),
};
