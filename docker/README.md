# Database test containers

The Compose file defines separate `postgres`, `postgis`, `mysql`, `mariadb`, `mongodb`, `sqlserver`, `oracle` and `redis` profiles. Each service binds only to `127.0.0.1` and uses a dedicated named volume. Compose does not reference other project containers or volumes.

1. Copy `.env.example` to `.env` in this folder and replace each local test password with a random value. Never commit `.env`.
2. Start only the required profile. Examples:

   ```powershell
   docker compose --env-file docker/.env -f docker/compose.yaml --profile postgres up -d postgres
   docker compose --env-file docker/.env -f docker/compose.yaml --profile postgis up -d postgis
   docker compose --env-file docker/.env -f docker/compose.yaml --profile mysql up -d mysql
   docker compose --env-file docker/.env -f docker/compose.yaml --profile mariadb up -d mariadb
   docker compose --env-file docker/.env -f docker/compose.yaml --profile mongodb up -d mongodb
   docker compose --env-file docker/.env -f docker/compose.yaml --profile sqlserver up -d sqlserver
   docker compose --env-file docker/.env -f docker/compose.yaml --profile oracle up -d oracle
   docker compose --env-file docker/.env -f docker/compose.yaml --profile redis up -d redis
   ```

3. Use the selected service's local port and test credentials only for this project. MySQL listens on `127.0.0.1:23306`; MariaDB listens on `127.0.0.1:23307`; MongoDB listens on `127.0.0.1:27018`; SQL Server listens on `127.0.0.1:21433`; Oracle Free listens on `127.0.0.1:21521` and exposes the `FREEPDB1` service; Redis listens on `127.0.0.1:26379` (with `--requirepass` and append-only persistence on `redis-test-data`).
4. Stop a service with the same Compose file and profile when finished. Keep its named volume unless you explicitly decide to remove this project's test data.

After building the CLI, run `pnpm run test:integration:sql` to test both MySQL and MariaDB. It creates unique test tables and views and removes only those objects afterward.

SQL Server runs Developer edition for local testing. Its Compose profile sets `ACCEPT_EULA=Y` only with explicit authorization; the authorized service uses the separate `sqlserver-test-data` volume. Set `SQLSERVER_SA_PASSWORD` in the ignored `.env` file.

The PostGIS service is already running as `db-studio-postgis-test` on `127.0.0.1:25432`. MySQL and MariaDB are started only after their test task is authorized. Database round-trip smoke checks use uniquely named tables and clean up only those tables and views.

Oracle uses Oracle's official `database/free:latest-lite` image and the Oracle Free Use Terms and Conditions. Accept those terms before downloading or running the image. It has its own `oracle-test-data` volume and a 6 GiB memory limit. The smoke test uses the `SYSTEM` account and removes only its uniquely named test tables and view.

Redis uses `redis:7-alpine` with `127.0.0.1:26379`, password authentication (`REDIS_PASSWORD`, defaulting to `dbstudio_redis_test` if unset), and a dedicated `redis-test-data` volume. Run `pnpm run test:integration:redis` (web) or `cargo test --manifest-path crates/Cargo.toml -p db-core --test redis_live -- --ignored --nocapture` (rust) against the running container; both clean up their uniquely prefixed test keys (`dbstudio_it_*`) afterward.

## New engine profiles (Phase 1–4 live acceptance)

Additional profiles: `oceanbase` (`127.0.0.1:2881`, OceanBase CE 4.3.5-lts, ~6 GiB; conflicts with Oracle Free in the same Docker VM — run with `-IncludeOceanBase`), `pgvector` (`127.0.0.1:25434`), `neo4j` (`127.0.0.1:27687`, HTTP Cypher), `qdrant` (`127.0.0.1:26333`), `milvus` (`127.0.0.1:19530`, with `etcd-milvus` and a SeaweedFS S3 gateway on `db-studio-milvus-minio`), `tdengine` (`127.0.0.1:26041` REST / `26030` native), `clickhouse` (`127.0.0.1:28123`), `elasticsearch` (`127.0.0.1:29200`, security disabled), and `trino` (`127.0.0.1:28080`, `tpch/tiny` built in). All bind to `127.0.0.1` only.

One-command live acceptance:

```powershell
powershell -ExecutionPolicy Bypass -File docker\run-live-acceptance.ps1
```

It starts all profiles with `--wait`, then runs Web typecheck/build/all tests (`DBSTUDIO_LIVE_TESTS=1`), Rust `app-native` check, `db-core`/`storage-core` unit and contract tests, `live_docker` (legacy engines), `live_new_engines` (Neo4j/Qdrant/Milvus/TDengine/pgvector) and `app-native` binary tests (including GDAL live PostgreSQL/MySQL import-export).

To run the new-engine live tests alone:

```powershell
$env:DBSTUDIO_LIVE_TESTS = "1"
pnpm --filter @db-studio/database exec vitest run --dir src live-new-engines.test.ts
cargo test --manifest-path crates/Cargo.toml -p db-core --test live_new_engines -- --ignored --nocapture
```

The Web live suite is gated on `DBSTUDIO_LIVE_TESTS=1`; the Rust live suite uses `#[ignore]` and `--ignored`. Both read credentials from `docker/.env`. Note that existing named volumes created with older passwords must be reset or recreated before use; the runner script does not delete volumes.
