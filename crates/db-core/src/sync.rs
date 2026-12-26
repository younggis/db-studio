//! Table sync never uses a preview limit. Only a complete source stream can commit.
use super::*;
use mysql_async::prelude::Queryable;
use tokio::sync::mpsc;

pub async fn sync_snapshot(
    profile: &ConnectionProfile,
    schema: &str,
    table: &str,
    count: bool,
) -> Result<Value> {
    let columns = list_columns(profile, schema, table).await?;
    if columns.is_empty() {
        return Err(DbError::Query(format!("未找到表或字段：{table}")));
    }
    let row_count = if count {
        let name = qualified_ident(profile.engine, schema, table);
        let result = execute_query(profile, &format!("SELECT COUNT(*) FROM {name}"), 1).await?;
        let n = result
            .rows
            .first()
            .and_then(|row| row.values().next())
            .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
            .ok_or_else(|| DbError::Query("无法读取表行数".into()))?;
        Some(n)
    } else {
        None
    };
    Ok(serde_json::json!({"columns":columns,"rowCount":row_count}))
}

fn same_table(
    a: &ConnectionProfile,
    sa: &str,
    ta: &str,
    b: &ConnectionProfile,
    sb: &str,
    tb: &str,
) -> bool {
    if !ta.eq_ignore_ascii_case(tb) {
        return false;
    }
    if a.engine == b.engine && matches!(a.engine, DatabaseEngine::Sqlite | DatabaseEngine::Duckdb) {
        return a.path == b.path
            || matches!((&a.path,&b.path), (Some(x),Some(y))
            if std::fs::canonicalize(x).is_ok_and(|p| Some(p)==std::fs::canonicalize(y).ok()));
    }
    sa.eq_ignore_ascii_case(sb)
        && (a.id == b.id
            || (a.engine == b.engine
                && a.host == b.host
                && a.port == b.port
                && a.database == b.database
                && a.ssh.is_none()
                && b.ssh.is_none()))
}

fn err(e: impl std::fmt::Display) -> DbError {
    DbError::Query(e.to_string())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn transfer(
    src: &ConnectionProfile,
    ss: &str,
    st: &str,
    dst: &ConnectionProfile,
    ds: &str,
    dt: &str,
    replace: bool,
    size: usize,
    columns: &[ColumnInfo],
    pairs: &[(String, String)],
    progress: &mut (impl FnMut(usize) + Send),
) -> Result<usize> {
    use DatabaseEngine::*;
    if dst.read_only || same_table(src, ss, st, dst, ds, dt) {
        return Err(err("目标只读或与源表相同，已停止同步"));
    }
    let atomic = matches!(
        dst.engine,
        Sqlite
            | Postgres
            | Kingbase
            | Opengauss
            | Greenplum
            | Mysql
            | Mariadb
            | Tidb
            | Oceanbase
            | Sqlserver
            | Duckdb
    );
    if replace && !atomic {
        return Err(DbError::Unsupported(
            "该目标驱动尚不支持事务替换，目标表未修改".into(),
        ));
    }
    let target = qualified_ident(dst.engine, ds, dt);
    let source = qualified_ident(src.engine, ss, st);
    let existing = list_columns(dst, ds, dt).await?;
    if existing.is_empty() {
        let defs = pairs
            .iter()
            .map(|(a, b)| {
                let ty = columns
                    .iter()
                    .find(|c| c.name == *a)
                    .map(|c| c.data_type.as_str())
                    .unwrap_or("text");
                format!(
                    "{} {}",
                    ident(dst.engine, b),
                    map_migration_type(dst.engine, ty)
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        execute_query(dst, &format!("CREATE TABLE {target} ({defs})"), 1).await?;
    } else {
        for (_, name) in pairs {
            if !existing.iter().any(|c| &c.name == name) {
                return Err(err(format!("目标表 {target} 不存在映射字段：{name}")));
            }
        }
    }
    let projection = pairs
        .iter()
        .map(|(a, _)| ident(src.engine, a))
        .collect::<Vec<_>>()
        .join(",");
    let select = format!("SELECT {projection} FROM {source}");
    let names = pairs
        .iter()
        .map(|(_, b)| ident(dst.engine, b))
        .collect::<Vec<_>>()
        .join(",");
    let insert = format!("INSERT INTO {target} ({names}) VALUES ");
    let clear = (replace && !existing.is_empty()).then(|| format!("DELETE FROM {target}"));
    let size = if dst.engine == Sqlserver {
        size.min(1000)
    } else {
        size
    };
    // Keep SQLite's native types (including BLOBs and embedded NULs) across the transfer.
    if src.engine == Sqlite && dst.engine == Sqlite {
        let paths = (
            src.path.clone().unwrap_or_default(),
            dst.path.clone().unwrap_or_default(),
        );
        let width = pairs.len();
        let (updates, mut receiver) = mpsc::channel(2);
        let worker = tokio::task::spawn_blocking(move || -> Result<usize> {
            let input = sqlite::open_sqlite(&paths.0, true)?;
            let mut out = sqlite::open_sqlite(&paths.1, false)?;
            out.execute_batch("PRAGMA foreign_keys=ON")?;
            let mut stmt = input.prepare(&select)?;
            let mut rows = stmt.query([])?;
            let tx = out.transaction()?;
            if let Some(sql) = clear {
                tx.execute(&sql, [])?;
            }
            let mut n = 0;
            {
                let placeholders = vec!["?"; width].join(",");
                let mut add = tx.prepare(&format!("{insert}({placeholders})"))?;
                while let Some(row) = rows.next()? {
                    let vals = (0..width)
                        .map(|i| row.get::<_, rusqlite::types::Value>(i))
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    if add.execute(rusqlite::params_from_iter(vals))? != 1 {
                        return Err(err("目标表未写入预期行"));
                    }
                    n += 1;
                    if n % size == 0 {
                        updates.blocking_send(n).map_err(|_| err("同步已取消"))?;
                    }
                }
            }
            drop(rows);
            drop(stmt);
            if replace {
                verify_count(
                    n,
                    tx.query_row(&format!("SELECT COUNT(*) FROM {target}"), [], |r| r.get(0))?,
                )?;
            }
            if updates.is_closed() {
                return Err(err("同步已取消"));
            }
            tx.commit()?;
            Ok(n)
        });
        while let Some(n) = receiver.recv().await {
            progress(n);
        }
        let count = worker.await.map_err(err)??;
        if count % size != 0 {
            progress(count);
        }
        return Ok(count);
    }
    let (send, mut recv) = mpsc::channel(2);
    let producer = async {
        read_batches(src, &select, pairs, dst.engine, &insert, size, &send).await?;
        send.send(None).await.map_err(err)
    };
    let consumer = async {
        // Wait for a successful read (or explicit empty source) before acquiring
        // target locks. DuckDB memory databases share one connection mutex.
        let first = recv.recv().await.ok_or_else(|| err("源读取被中断"))?;
        let count_sql = format!("SELECT COUNT(*) FROM {target}");
        let tunnel = ssh_tunnel::open_if_configured(dst).await?;
        let profile = &tunnel.effective_profile;
        let mut total = 0usize;
        // EOF is explicit. Dropping the producer is never interpreted as success.
        macro_rules! batches {
            ($sql:ident, $exec:expr) => {{
                if let Some(ref $sql) = clear {
                    $exec;
                }
                let mut next = first;
                while let Some(($sql, n)) = next {
                    $exec;
                    total += n;
                    progress(total);
                    next = recv.recv().await.ok_or_else(|| err("源读取被中断"))?;
                }
            }};
        }
        match dst.engine {
            Postgres | Kingbase | Opengauss | Greenplum => {
                let mut client = postgres::connect_pg(profile).await?;
                let tx = client.transaction().await?;
                tx.batch_execute("SET LOCAL standard_conforming_strings = on")
                    .await?;
                batches!(sql, tx.batch_execute(&sql).await?);
                if replace {
                    let actual: i64 = tx.query_one(&count_sql, &[]).await?.try_get(0)?;
                    verify_count(total, actual)?;
                }
                tx.commit().await?;
            }
            Mysql | Mariadb | Tidb | Oceanbase => {
                let (_pool, mut conn) = mysql::connect_mysql(profile).await?;
                conn.query_drop("SET SESSION sql_mode = CONCAT_WS(',', NULLIF(@@sql_mode,''), 'NO_BACKSLASH_ESCAPES','STRICT_ALL_TABLES')").await.map_err(err)?;
                let mut tx = conn
                    .start_transaction(Default::default())
                    .await
                    .map_err(err)?;
                if replace {
                    tx.query_drop(format!("SELECT 1 FROM {target} LIMIT 0"))
                        .await
                        .map_err(err)?;
                    let engine: Option<String> = tx.exec_first(
                        "SELECT ENGINE FROM information_schema.tables WHERE table_schema=COALESCE(NULLIF(?,''),DATABASE()) AND table_name=?",
                        (ds,dt)).await.map_err(err)?;
                    if !engine.is_some_and(|e| e.eq_ignore_ascii_case("InnoDB")) {
                        return Err(err("仅允许在已确认支持事务的 InnoDB 表上替换"));
                    }
                }
                batches!(sql, tx.query_drop(sql.as_str()).await.map_err(err)?);
                if replace {
                    let actual: i64 = tx
                        .query_first(&count_sql)
                        .await
                        .map_err(err)?
                        .ok_or_else(|| err("未读取目标行数"))?;
                    verify_count(total, actual)?;
                }
                tx.commit().await.map_err(err)?;
            }
            Sqlserver => {
                let mut client = sqlserver::connect_sqlserver(profile).await?;
                client
                    .simple_query("SET XACT_ABORT ON; BEGIN TRANSACTION")
                    .await
                    .map_err(err)?
                    .into_results()
                    .await
                    .map_err(err)?;
                batches!(
                    sql,
                    client
                        .simple_query(sql.as_str())
                        .await
                        .map_err(err)?
                        .into_results()
                        .await
                        .map_err(err)?
                );
                if replace {
                    let row = client
                        .simple_query(format!("SELECT COUNT_BIG(*) FROM {target}"))
                        .await
                        .map_err(err)?
                        .into_row()
                        .await
                        .map_err(err)?
                        .ok_or_else(|| err("未读取目标行数"))?;
                    verify_count(
                        total,
                        row.try_get(0)
                            .map_err(err)?
                            .ok_or_else(|| err("未读取目标行数"))?,
                    )?;
                }
                client
                    .simple_query("COMMIT TRANSACTION")
                    .await
                    .map_err(err)?
                    .into_results()
                    .await
                    .map_err(err)?;
            }
            Sqlite => {
                let conn = sqlite::open_sqlite(dst.path.as_deref().unwrap_or_default(), false)?;
                conn.execute_batch("PRAGMA foreign_keys=ON; BEGIN")?;
                batches!(sql, conn.execute(&sql, [])?);
                if replace {
                    verify_count(total, conn.query_row(&count_sql, [], |r| r.get(0))?)?;
                }
                conn.execute_batch("COMMIT")?;
            }
            #[cfg(feature = "duckdb-bundled")]
            Duckdb => {
                let path = dst.path.clone().unwrap_or_else(|| ":memory:".into());
                total = tokio::task::spawn_blocking(move || {
                    duckdb::with_connection(&path, false, |conn| {
                        let tx = conn.unchecked_transaction().map_err(err)?;
                        if let Some(sql) = clear {
                            tx.execute_batch(&sql).map_err(err)?;
                        }
                        let mut count = 0;
                        let mut next = first;
                        while let Some((sql, n)) = next {
                            tx.execute_batch(&sql).map_err(err)?;
                            count += n;
                            next = recv.blocking_recv().ok_or_else(|| err("源读取被中断"))?;
                        }
                        if replace {
                            verify_count(
                                count,
                                tx.query_row(&count_sql, [], |r| r.get(0)).map_err(err)?,
                            )?;
                        }
                        tx.commit().map_err(err)?;
                        Ok(count)
                    })
                })
                .await
                .map_err(err)??;
                progress(total);
            }
            _ if !replace => {
                batches!(sql, execute_query(dst, &sql, 1).await?);
            }
            _ => return Err(err("目标不支持事务替换")),
        }
        Ok(total)
    };
    let (_, n) = tokio::try_join!(producer, consumer)?;
    Ok(n)
}

fn verify_count(expected: usize, actual: i64) -> Result<()> {
    if usize::try_from(actual).ok() != Some(expected) {
        return Err(err(format!(
            "目标表行数 {actual} 与源表 {expected} 不一致，取消替换"
        )));
    }
    Ok(())
}

type Batch = Option<(String, usize)>;

async fn read_batches(
    src: &ConnectionProfile,
    select: &str,
    pairs: &[(String, String)],
    engine: DatabaseEngine,
    header: &str,
    size: usize,
    send: &mpsc::Sender<Batch>,
) -> Result<()> {
    use futures_util::{pin_mut, TryStreamExt};
    use DatabaseEngine::*;
    let mut batch = Vec::with_capacity(size);
    let mut bytes = 0usize;
    macro_rules! push {
        ($vals:expr) => {{
            let values: Vec<Value> = $vals;
            let row = values
                .iter()
                .map(|v| {
                    let val = sql_literal(engine, v);
                    if engine == Sqlserver && val.starts_with('\'') {
                        format!("N{val}")
                    } else {
                        val
                    }
                })
                .collect::<Vec<_>>()
                .join(",");
            if row.contains('\0') {
                return Err(err("字段包含不能用 SQL 文本传输的空字符"));
            }
            bytes += row.len();
            batch.push(format!("({row})"));
            if batch.len() >= size || bytes >= 4 * 1024 * 1024 {
                send.send(Some((format!("{header}{}", batch.join(",")), batch.len())))
                    .await
                    .map_err(err)?;
                batch.clear();
                bytes = 0;
            }
        }};
    }
    match src.engine {
        Postgres | Kingbase | Opengauss | Greenplum => {
            let tunnel = ssh_tunnel::open_if_configured(src).await?;
            let client = postgres::connect_pg(&tunnel.effective_profile).await?;
            let stream = client.simple_query_raw(select).await?;
            pin_mut!(stream);
            while let Some(msg) = stream.try_next().await? {
                if let tokio_postgres::SimpleQueryMessage::Row(row) = msg {
                    push!((0..pairs.len()).map(|i| Value::from(row.get(i))).collect());
                }
            }
        }
        Mysql | Mariadb | Tidb | Oceanbase | Doris | Starrocks => {
            let tunnel = ssh_tunnel::open_if_configured(src).await?;
            let (_pool, mut conn) = mysql::connect_mysql(&tunnel.effective_profile).await?;
            let mut rows = conn.query_iter(select).await.map_err(err)?;
            while let Some(row) = rows.next().await.map_err(err)? {
                let values = row.unwrap();
                if values.iter().any(
                    |v| matches!(v,mysql_async::Value::Bytes(b) if std::str::from_utf8(b).is_err()),
                ) {
                    return Err(err("二进制字段不支持跨库文本同步"));
                }
                push!(values.into_iter().map(mysql::mysql_val_to_json).collect());
            }
        }
        Sqlite => {
            let path = src.path.clone().unwrap_or_default();
            let sql = select.to_owned();
            let width = pairs.len();
            let (tx, mut rx) = mpsc::channel(32);
            let reader = tokio::task::spawn_blocking(move || -> Result<()> {
                let conn = sqlite::open_sqlite(&path, true)?;
                let mut stmt = conn.prepare(&sql)?;
                let mut rows = stmt.query([])?;
                while let Some(row) = rows.next()? {
                    let mut vals = Vec::with_capacity(width);
                    for idx in 0..width {
                        use rusqlite::types::ValueRef;
                        vals.push(match row.get_ref(idx)? {
                            ValueRef::Null => Value::Null,
                            ValueRef::Integer(i) => Value::from(i),
                            ValueRef::Real(f) if f.is_finite() => Value::from(f),
                            ValueRef::Text(bytes) => {
                                Value::from(std::str::from_utf8(bytes).map_err(err)?)
                            }
                            _ => return Err(err("二进制或非有限值不支持跨库文本同步")),
                        });
                    }
                    tx.blocking_send(vals).map_err(err)?;
                }
                Ok(())
            });
            while let Some(vals) = rx.recv().await {
                push!(vals);
            }
            reader.await.map_err(err)??;
        }
        _ => {
            let result = execute_query_full(src, select).await?;
            if result
                .preview
                .is_some_and(|p| p.has_more || p.omitted_rows > 0)
            {
                return Err(err("源结果被截断，停止同步"));
            }
            for row in result.rows {
                let vals = result
                    .columns
                    .iter()
                    .map(|k| row.get(k).cloned().ok_or_else(|| err("源字段缺失")))
                    .collect::<Result<Vec<_>>>()?;
                if vals.len() != pairs.len() {
                    return Err(err("源字段数不一致"));
                }
                push!(vals);
            }
        }
    }
    if !batch.is_empty() {
        send.send(Some((format!("{header}{}", batch.join(",")), batch.len())))
            .await
            .map_err(err)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "duckdb-bundled")]
    #[tokio::test]
    async fn duckdb_rolls_back_if_source_fails_after_first_batch() {
        let file = std::env::temp_dir().join(format!("sync-{}.sqlite", uuid::Uuid::new_v4()));
        let p = ConnectionProfile::new_sqlite("test", file.display().to_string());
        let mut dst = ConnectionProfile::new_sqlite("duck", ":memory:");
        dst.engine = DatabaseEngine::Duckdb;
        let db = rusqlite::Connection::open(&file).unwrap();
        db.execute_batch("CREATE TABLE src(id); INSERT INTO src VALUES(1),(2),(x'00ff')")
            .unwrap();
        execute_query(&dst, "CREATE TABLE sync_rollback_test(id INTEGER)", 1)
            .await
            .unwrap();
        execute_query(&dst, "INSERT INTO sync_rollback_test VALUES (42)", 1)
            .await
            .unwrap();
        let sync = || {
            sync_table(
                &p,
                "main",
                "src",
                &dst,
                "main",
                "sync_rollback_test",
                true,
                1,
            )
        };
        assert!(sync().await.is_err());
        let result = execute_query(&dst, "SELECT id FROM sync_rollback_test", 10)
            .await
            .unwrap();
        assert_eq!(result.rows.len(), 1);
        assert_eq!(result.rows[0]["id"], 42);
        db.execute_batch("DELETE FROM src WHERE typeof(id)='blob'")
            .unwrap();
        assert_eq!(sync().await.unwrap(), 2);
        execute_query(&dst, "DROP TABLE sync_rollback_test", 1)
            .await
            .unwrap();
        drop(db);
        std::fs::remove_file(file).unwrap();
    }

    #[tokio::test]
    async fn sync_is_atomic_and_page_size_never_limits_total() {
        let file = std::env::temp_dir().join(format!("sync-{}.sqlite", uuid::Uuid::new_v4()));
        let p = ConnectionProfile::new_sqlite("test", file.display().to_string());
        let db = rusqlite::Connection::open(&file).unwrap();
        db.execute_batch(
            "CREATE TABLE src(id INTEGER, v BLOB);
            CREATE TABLE dst(id INTEGER PRIMARY KEY CHECK(id<>501), v BLOB);
            INSERT INTO dst VALUES(9000,NULL);
            WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<1501)
            INSERT INTO src SELECT i,x'00ffff' FROM n;",
        )
        .unwrap();
        let sync = |replace| sync_table(&p, "main", "src", &p, "main", "dst", replace, 500);
        for replace in [true, false] {
            assert!(sync(replace).await.is_err());
            assert_eq!(
                db.query_row("SELECT group_concat(id) FROM dst", [], |r| r
                    .get::<_, String>(0))
                    .unwrap(),
                "9000"
            );
        }
        assert!(sync_table(&p, "main", "src", &p, "", "SRC", true, 500)
            .await
            .is_err());
        db.execute_batch("DROP TABLE dst; CREATE TABLE dst(id INTEGER, v BLOB);")
            .unwrap();
        let mut updates = Vec::new();
        assert_eq!(
            sync_table_with(&p, "main", "src", &p, "main", "dst", true, 500, None, |n| {
                updates.push(n)
            })
            .await
            .unwrap(),
            1501
        );
        assert_eq!(updates, vec![500, 1000, 1500, 1501]);
        assert_eq!(sync(false).await.unwrap(), 1501);
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM dst WHERE v=x'00ffff'", [], |r| r
                .get::<_, usize>(0))
                .unwrap(),
            3002
        );
        db.execute_batch("DELETE FROM src").unwrap();
        assert_eq!(sync(true).await.unwrap(), 0);
        assert_eq!(
            sync_snapshot(&p, "main", "dst", true).await.unwrap()["rowCount"],
            0
        );
        drop(db);
        std::fs::remove_file(file).unwrap();
    }
}
