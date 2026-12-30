//! Dameng DM8 dynamic client library adapter (`dmdpi.dll` / `libdmdpi.so`).
//!
//! DM8 uses a proprietary wire protocol without a mature pure-Rust driver.
//! Using `libloading`, this adapter loads Dameng's official DPI library on
//! demand at runtime (zero link-time dependency, zero startup overhead when
//! DM8 is not used), sets UTF-8 (`DSQL_ATTR_LOCAL_CODE = PG_UTF8`), and
//! exposes the same async interface as every other `db-core` driver.

use std::ffi::{c_void, CStr, CString};
use std::path::PathBuf;
use std::time::Instant;

use libloading::{Library, Symbol};
use serde_json::{Map, Value};
use storage_core::ConnectionProfile;

use crate::{
    unique_columns, ColumnInfo, DbError, QueryPreviewMeta, QueryResult, Result, TableInfo,
    PREVIEW_MAX_BYTES,
};

type DpiReturn = i16;
type DHandle = *mut c_void;

const DSQL_NULL_DATA: isize = -1;
const DSQL_SUCCESS: DpiReturn = 0;
const DSQL_SUCCESS_WITH_INFO: DpiReturn = 1;
const DSQL_NO_DATA: DpiReturn = 100;
const DSQL_HANDLE_ENV: i16 = 1;
const DSQL_HANDLE_DBC: i16 = 2;
const DSQL_HANDLE_STMT: i16 = 3;
const DSQL_C_NCHAR: i16 = 0;
const DSQL_ATTR_LOCAL_CODE: i32 = 12345;
const PG_UTF8: usize = 1;

#[inline]
fn dpi_succeeded(rc: DpiReturn) -> bool {
    rc == DSQL_SUCCESS || rc == DSQL_SUCCESS_WITH_INFO
}

/// Candidate shared library names for DM8 dynamic loading (DPI first).
pub fn candidate_library_names() -> &'static [&'static str] {
    #[cfg(target_os = "windows")]
    {
        &["dmdpi.dll", "dmdci.dll", "dodbc.dll"]
    }
    #[cfg(not(target_os = "windows"))]
    {
        &["libdmdpi.so", "libdmoci.so", "libdodbc.so"]
    }
}

/// Probe result describing whether a local DM8 official client library was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dm8BridgeStatus {
    pub available: bool,
    pub library_path: Option<PathBuf>,
    pub message: String,
}

/// Probes `DM8_CLIENT_PATH`, `PATH`, and default Dameng install directories.
pub fn probe_client_library() -> Dm8BridgeStatus {
    let mut search_dirs: Vec<PathBuf> = Vec::new();
    if let Ok(custom) = std::env::var("DM8_CLIENT_PATH") {
        let p = PathBuf::from(custom);
        if p.is_file() {
            return Dm8BridgeStatus {
                available: true,
                library_path: Some(p.clone()),
                message: format!("检测到 DM8 官方客户端库：{}", p.display()),
            };
        }
        search_dirs.push(p);
    }
    #[cfg(target_os = "windows")]
    {
        search_dirs.push(PathBuf::from(r"C:\dmdbms\bin"));
        search_dirs.push(PathBuf::from(r"D:\dmdbms\bin"));
    }
    #[cfg(not(target_os = "windows"))]
    {
        search_dirs.push(PathBuf::from("/opt/dmdbms/bin"));
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for entry in std::env::split_paths(&path_var) {
            search_dirs.push(entry);
        }
    }

    for dir in search_dirs {
        for lib in candidate_library_names() {
            let candidate = dir.join(lib);
            if candidate.is_file() {
                return Dm8BridgeStatus {
                    available: true,
                    library_path: Some(candidate.clone()),
                    message: format!("检测到 DM8 官方客户端库：{}", candidate.display()),
                };
            }
        }
    }

    Dm8BridgeStatus {
        available: false,
        library_path: None,
        message: format!(
            "未检测到达梦 DM8 官方客户端库（{}）。请安装 DM8 开发版/客户端并设置 DM8_CLIENT_PATH 环境变量指向 bin 目录。",
            candidate_library_names().join(" / ")
        ),
    }
}

/// Builds a DM8 `DMGEO2` spatial WKT preview expression for a geometry column.
pub fn dmgeo2_as_wkt_expr(column: &str) -> String {
    let escaped = column.replace('"', "\"\"");
    format!("DMGEO2.ST_ASTEXT(\"{escaped}\")")
}

/// Builds a DM8 table-listing query compatible with Oracle-like system views.
pub fn list_tables_sql(schema: &str) -> String {
    let s = schema.replace('\'', "''").to_ascii_uppercase();
    format!(
        "SELECT TABLE_NAME, 'TABLE' AS TABLE_TYPE FROM ALL_TABLES WHERE OWNER = '{s}' \
         UNION ALL \
         SELECT VIEW_NAME AS TABLE_NAME, 'VIEW' AS TABLE_TYPE FROM ALL_VIEWS WHERE OWNER = '{s}' \
         ORDER BY TABLE_NAME"
    )
}

fn load_dpi_library() -> Result<Library> {
    let status = probe_client_library();
    let path = status
        .library_path
        .ok_or_else(|| DbError::Unsupported(status.message))?;
    // Ensure dependent DLLs (incl. external_crypto_libs/openssl1.1.1_crypto.dll)
    // and DM_HOME can be resolved on Windows regardless of the host executable directory.
    if let Some(dir) = path.parent() {
        if std::env::var_os("DM_HOME").is_none() {
            if let Some(home) = dir.parent() {
                std::env::set_var("DM_HOME", home);
            }
        }
        let crypto_dir = dir.join("external_crypto_libs");
        if let Ok(existing) = std::env::var("PATH") {
            let dir_str = dir.to_string_lossy();
            let crypto_str = crypto_dir.to_string_lossy();
            let mut prefix = Vec::new();
            if crypto_dir.is_dir() && !existing.contains(&*crypto_str) {
                prefix.push(crypto_str.into_owned());
            }
            if !existing.contains(&*dir_str) {
                prefix.push(dir_str.into_owned());
            }
            if !prefix.is_empty() {
                std::env::set_var("PATH", format!("{};{existing}", prefix.join(";")));
            }
        }
        let crypto_dll = crypto_dir.join("openssl1.1.1_crypto.dll");
        if crypto_dll.is_file() {
            if let Ok(crypto_lib) = unsafe { Library::new(&crypto_dll) } {
                std::mem::forget(crypto_lib);
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        use libloading::os::windows::Library as WinLibrary;
        const LOAD_WITH_ALTERED_SEARCH_PATH: u32 = 0x00000008;
        let win_lib = unsafe {
            WinLibrary::load_with_flags(&path, LOAD_WITH_ALTERED_SEARCH_PATH)
        }
        .map_err(|e| DbError::Connection(format!("加载 DM8 客户端库 {} 失败：{e}", path.display())))?;
        Ok(win_lib.into())
    }
    #[cfg(not(target_os = "windows"))]
    {
        unsafe { Library::new(&path) }
            .map_err(|e| DbError::Connection(format!("加载 DM8 客户端库 {} 失败：{e}", path.display())))
    }
}

unsafe fn diag_message(lib: &Library, hndl_type: i16, hndl: DHandle) -> String {
    let get_diag: Symbol<
        unsafe extern "C" fn(i16, DHandle, i16, *mut i32, *mut u8, i16, *mut i16) -> DpiReturn,
    > = match lib.get(b"dpi_get_diag_rec\0") {
        Ok(s) => s,
        Err(_) => return "未知 DM8 错误".into(),
    };
    let mut err_code: i32 = 0;
    let mut buf = vec![0u8; 1024];
    let mut msg_len: i16 = 0;
    let rc = get_diag(
        hndl_type,
        hndl,
        1,
        &mut err_code,
        buf.as_mut_ptr(),
        buf.len() as i16,
        &mut msg_len,
    );
    if dpi_succeeded(rc) {
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        let text = String::from_utf8_lossy(&buf[..end]).trim().to_string();
        if text.is_empty() {
            format!("DM8 错误码 {err_code}")
        } else {
            format!("[{err_code}] {text}")
        }
    } else {
        "DM8 调用失败（无诊断信息）".into()
    }
}

struct DpiSession {
    lib: Library,
    henv: DHandle,
    hcon: DHandle,
}

impl DpiSession {
    fn connect(host: &str, port: u16, user: &str, password: &str) -> Result<Self> {
        let lib = load_dpi_library()?;
        unsafe {
            let alloc_env: Symbol<unsafe extern "C" fn(*mut DHandle) -> DpiReturn> = lib
                .get(b"dpi_alloc_env\0")
                .map_err(|e| DbError::Connection(format!("缺失 dpi_alloc_env: {e}")))?;
            let set_env_attr: Symbol<
                unsafe extern "C" fn(DHandle, i32, *mut c_void, i32) -> DpiReturn,
            > = lib
                .get(b"dpi_set_env_attr\0")
                .map_err(|e| DbError::Connection(format!("缺失 dpi_set_env_attr: {e}")))?;
            let alloc_con: Symbol<unsafe extern "C" fn(DHandle, *mut DHandle) -> DpiReturn> = lib
                .get(b"dpi_alloc_con\0")
                .map_err(|e| DbError::Connection(format!("缺失 dpi_alloc_con: {e}")))?;
            let login: Symbol<
                unsafe extern "C" fn(DHandle, *const i8, *const i8, *const i8) -> DpiReturn,
            > = lib
                .get(b"dpi_login\0")
                .map_err(|e| DbError::Connection(format!("缺失 dpi_login: {e}")))?;

            let mut henv: DHandle = std::ptr::null_mut();
            if !dpi_succeeded(alloc_env(&mut henv)) {
                return Err(DbError::Connection("DM8 dpi_alloc_env 失败".into()));
            }
            // Request UTF-8 encoding from DPI.
            let _ = set_env_attr(henv, DSQL_ATTR_LOCAL_CODE, PG_UTF8 as *mut c_void, 0);

            let mut hcon: DHandle = std::ptr::null_mut();
            if !dpi_succeeded(alloc_con(henv, &mut hcon)) {
                let msg = diag_message(&lib, DSQL_HANDLE_ENV, henv);
                if let Ok(free_env) =
                    lib.get::<unsafe extern "C" fn(DHandle) -> DpiReturn>(b"dpi_free_env\0")
                {
                    let _ = free_env(henv);
                }
                return Err(DbError::Connection(format!("DM8 dpi_alloc_con 失败：{msg}")));
            }

            let svr = CString::new(format!("{host}:{port}"))
                .map_err(|e| DbError::Connection(e.to_string()))?;
            let usr = CString::new(user).map_err(|e| DbError::Connection(e.to_string()))?;
            let pwd = CString::new(password).map_err(|e| DbError::Connection(e.to_string()))?;
            let rc = login(hcon, svr.as_ptr(), usr.as_ptr(), pwd.as_ptr());
            if !dpi_succeeded(rc) {
                let msg = diag_message(&lib, DSQL_HANDLE_DBC, hcon);
                if let Ok(free_con) =
                    lib.get::<unsafe extern "C" fn(DHandle) -> DpiReturn>(b"dpi_free_con\0")
                {
                    let _ = free_con(hcon);
                }
                if let Ok(free_env) =
                    lib.get::<unsafe extern "C" fn(DHandle) -> DpiReturn>(b"dpi_free_env\0")
                {
                    let _ = free_env(henv);
                }
                return Err(DbError::Connection(format!("DM8 登录失败：{msg}")));
            }

            Ok(Self { lib, henv, hcon })
        }
    }

    fn execute(&self, sql: &str, max_rows: usize, max_bytes: usize) -> Result<QueryResult> {
        let started = Instant::now();
        let trimmed = sql.trim().trim_end_matches(';').trim();
        if trimmed.is_empty() {
            return Err(DbError::Query("SQL 语句为空".into()));
        }
        let sql_c = CString::new(trimmed).map_err(|e| DbError::Query(e.to_string()))?;

        unsafe {
            let alloc_stmt: Symbol<unsafe extern "C" fn(DHandle, *mut DHandle) -> DpiReturn> = self
                .lib
                .get(b"dpi_alloc_stmt\0")
                .map_err(|e| DbError::Query(e.to_string()))?;
            let free_stmt: Symbol<unsafe extern "C" fn(DHandle) -> DpiReturn> = self
                .lib
                .get(b"dpi_free_stmt\0")
                .map_err(|e| DbError::Query(e.to_string()))?;
            let exec_direct: Symbol<unsafe extern "C" fn(DHandle, *const i8) -> DpiReturn> = self
                .lib
                .get(b"dpi_exec_direct\0")
                .map_err(|e| DbError::Query(e.to_string()))?;
            let num_cols: Symbol<unsafe extern "C" fn(DHandle, *mut i16) -> DpiReturn> = self
                .lib
                .get(b"dpi_number_columns\0")
                .map_err(|e| DbError::Query(e.to_string()))?;
            let desc_col: Symbol<
                unsafe extern "C" fn(
                    DHandle,
                    i16,
                    *mut u8,
                    i16,
                    *mut i16,
                    *mut i16,
                    *mut usize,
                    *mut i16,
                    *mut i16,
                ) -> DpiReturn,
            > = self
                .lib
                .get(b"dpi_desc_column\0")
                .map_err(|e| DbError::Query(e.to_string()))?;
            let fetch: Symbol<unsafe extern "C" fn(DHandle, *mut usize) -> DpiReturn> = self
                .lib
                .get(b"dpi_fetch\0")
                .map_err(|e| DbError::Query(e.to_string()))?;
            let get_data: Symbol<
                unsafe extern "C" fn(DHandle, u16, i16, *mut u8, isize, *mut isize) -> DpiReturn,
            > = self
                .lib
                .get(b"dpi_get_data\0")
                .map_err(|e| DbError::Query(e.to_string()))?;
            let row_count_fn: Symbol<unsafe extern "C" fn(DHandle, *mut i64) -> DpiReturn> = self
                .lib
                .get(b"dpi_row_count\0")
                .map_err(|e| DbError::Query(e.to_string()))?;

            let mut hstmt: DHandle = std::ptr::null_mut();
            if !dpi_succeeded(alloc_stmt(self.hcon, &mut hstmt)) {
                let msg = diag_message(&self.lib, DSQL_HANDLE_DBC, self.hcon);
                return Err(DbError::Query(format!("DM8 alloc_stmt 失败：{msg}")));
            }

            let exec_rc = exec_direct(hstmt, sql_c.as_ptr());
            if !dpi_succeeded(exec_rc) {
                let msg = diag_message(&self.lib, DSQL_HANDLE_STMT, hstmt);
                let _ = free_stmt(hstmt);
                return Err(DbError::Query(format!("DM8 SQL 执行失败：{msg}")));
            }

            let mut col_cnt: i16 = 0;
            let _ = num_cols(hstmt, &mut col_cnt);
            if col_cnt <= 0 {
                let mut affected: i64 = 0;
                let _ = row_count_fn(hstmt, &mut affected);
                let _ = free_stmt(hstmt);
                let count = affected.max(0) as usize;
                return Ok(QueryResult {
                    vector_columns: Vec::new(),
                    columns: Vec::new(),
                    rows: Vec::new(),
                    row_count: count,
                    duration_ms: started.elapsed().as_millis() as u64,
                    command: format!("OK ({count})"),
                    preview: None,
                    graph: None,
                });
            }

            let mut raw_cols = Vec::with_capacity(col_cnt as usize);
            for i in 1..=col_cnt {
                let mut name_buf = vec![0u8; 256];
                let mut name_len: i16 = 0;
                let mut sqltype: i16 = 0;
                let mut col_sz: usize = 0;
                let mut dec_digits: i16 = 0;
                let mut nullable: i16 = 0;
                let rc = desc_col(
                    hstmt,
                    i,
                    name_buf.as_mut_ptr(),
                    name_buf.len() as i16,
                    &mut name_len,
                    &mut sqltype,
                    &mut col_sz,
                    &mut dec_digits,
                    &mut nullable,
                );
                let col_name = if dpi_succeeded(rc) {
                    let end = name_buf.iter().position(|&b| b == 0).unwrap_or(name_buf.len());
                    String::from_utf8_lossy(&name_buf[..end]).into_owned()
                } else {
                    format!("COL_{i}")
                };
                raw_cols.push(col_name);
            }
            let columns = unique_columns(raw_cols);

            let mut out_rows = Vec::new();
            let mut total_bytes = 0usize;
            let mut omitted_rows = 0usize;
            let mut val_buf = vec![0u8; 64 * 1024];

            loop {
                let mut fetched: usize = 0;
                let frc = fetch(hstmt, &mut fetched);
                if frc == DSQL_NO_DATA || !dpi_succeeded(frc) {
                    break;
                }
                if out_rows.len() >= max_rows || total_bytes >= max_bytes {
                    omitted_rows += 1;
                    continue;
                }
                let mut map = Map::with_capacity(columns.len());
                for (idx, col) in columns.iter().enumerate() {
                    let mut ind: isize = 0;
                    let grc = get_data(
                        hstmt,
                        (idx + 1) as u16,
                        DSQL_C_NCHAR,
                        val_buf.as_mut_ptr(),
                        val_buf.len() as isize,
                        &mut ind,
                    );
                    let val = if !dpi_succeeded(grc) || ind == DSQL_NULL_DATA {
                        Value::Null
                    } else {
                        let s = CStr::from_ptr(val_buf.as_ptr() as *const i8)
                            .to_string_lossy()
                            .into_owned();
                        total_bytes += s.len();
                        Value::String(s)
                    };
                    map.insert(col.clone(), val);
                }
                out_rows.push(map);
            }

            let _ = free_stmt(hstmt);
            let row_count = out_rows.len() + omitted_rows;
            let preview = if omitted_rows > 0 {
                Some(QueryPreviewMeta {
                    has_more: true,
                    omitted_rows,
                    omitted_cells: 0,
            total_bytes,
                })
            } else {
                None
            };
            Ok(QueryResult {
                vector_columns: Vec::new(),
                columns,
                rows: out_rows,
                row_count,
                duration_ms: started.elapsed().as_millis() as u64,
                command: format!("SELECT {row_count}"),
                preview,
                graph: None,
            })
        }
    }
}

impl Drop for DpiSession {
    fn drop(&mut self) {
        unsafe {
            if let Ok(logout) =
                self.lib.get::<unsafe extern "C" fn(DHandle) -> DpiReturn>(b"dpi_logout\0")
            {
                let _ = logout(self.hcon);
            }
            if let Ok(free_con) =
                self.lib.get::<unsafe extern "C" fn(DHandle) -> DpiReturn>(b"dpi_free_con\0")
            {
                let _ = free_con(self.hcon);
            }
            if let Ok(free_env) =
                self.lib.get::<unsafe extern "C" fn(DHandle) -> DpiReturn>(b"dpi_free_env\0")
            {
                let _ = free_env(self.henv);
            }
        }
    }
}

fn conn_params(profile: &ConnectionProfile) -> (String, u16, String, String) {
    let host = profile.host.clone().unwrap_or_else(|| "127.0.0.1".into());
    let port = profile.port.unwrap_or(5236);
    let user = profile.user.clone().unwrap_or_else(|| "SYSDBA".into());
    let pass = profile.password.clone().unwrap_or_default();
    (host, port, user, pass)
}

pub async fn dm8_version(profile: &ConnectionProfile) -> Result<String> {
    let (host, port, user, pass) = conn_params(profile);
    tokio::task::spawn_blocking(move || {
        let sess = DpiSession::connect(&host, port, &user, &pass)?;
        let res = sess.execute("SELECT BANNER FROM V$VERSION WHERE ROWNUM = 1", 1, 4096)?;
        let ver = res
            .rows
            .first()
            .and_then(|r| r.values().next())
            .and_then(Value::as_str)
            .unwrap_or("DM Database Server V8")
            .to_string();
        Ok(ver)
    })
    .await
    .map_err(|e| DbError::Connection(e.to_string()))?
}

pub async fn list_schemas(profile: &ConnectionProfile) -> Result<Vec<String>> {
    let res = execute_query(
        profile,
        "SELECT DISTINCT OWNER FROM ALL_TABLES ORDER BY OWNER",
        500,
    )
    .await?;
    Ok(res
        .rows
        .into_iter()
        .filter_map(|r| r.values().next().and_then(Value::as_str).map(String::from))
        .collect())
}

pub async fn list_tables(
    profile: &ConnectionProfile,
    schema: &str,
    limit: usize,
) -> Result<Vec<TableInfo>> {
    let sql = list_tables_sql(schema);
    let res = execute_query(profile, &sql, limit.clamp(1, 10_000)).await?;
    Ok(res
        .rows
        .into_iter()
        .filter_map(|r| {
            let name = r
                .get("TABLE_NAME")
                .or_else(|| r.values().next())
                .and_then(Value::as_str)?
                .to_string();
            let ttype = r
                .get("TABLE_TYPE")
                .and_then(Value::as_str)
                .unwrap_or("TABLE");
            Some(TableInfo {
                schema: schema.to_string(),
                name,
                table_type: if ttype.eq_ignore_ascii_case("VIEW") {
                    "view".into()
                } else {
                    "table".into()
                },
                estimated_rows: None,
                geometry_columns: Vec::new(),
                distribution: None,
                time_series_kind: None,
                stable_name: None,
            })
        })
        .collect())
}

pub async fn list_columns(
    profile: &ConnectionProfile,
    schema: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>> {
    let s = schema.replace('\'', "''").to_ascii_uppercase();
    let t = table.replace('\'', "''").to_ascii_uppercase();
    let sql = format!(
        "SELECT COLUMN_NAME, DATA_TYPE, NULLABLE, DATA_DEFAULT \
         FROM ALL_TAB_COLUMNS \
         WHERE OWNER = '{s}' AND TABLE_NAME = '{t}' \
         ORDER BY COLUMN_ID"
    );
    let res = execute_query(profile, &sql, 2000).await?;
    Ok(res
        .rows
        .into_iter()
        .filter_map(|r| {
            let name = r.get("COLUMN_NAME").and_then(Value::as_str)?.to_string();
            let data_type = r
                .get("DATA_TYPE")
                .and_then(Value::as_str)
                .unwrap_or("VARCHAR")
                .to_string();
            let nullable = r
                .get("NULLABLE")
                .and_then(Value::as_str)
                .map(|v| v != "N")
                .unwrap_or(true);
            let default_value = r
                .get("DATA_DEFAULT")
                .and_then(Value::as_str)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty());
            Some(ColumnInfo {
                name,
                data_type,
                nullable,
                primary_key: false,
                default_value,
            })
        })
        .collect())
}

pub async fn execute_query(
    profile: &ConnectionProfile,
    sql: &str,
    max_rows: usize,
) -> Result<QueryResult> {
    let (host, port, user, pass) = conn_params(profile);
    let sql = sql.to_string();
    tokio::task::spawn_blocking(move || {
        let sess = DpiSession::connect(&host, port, &user, &pass)?;
        sess.execute(&sql, max_rows, PREVIEW_MAX_BYTES)
    })
    .await
    .map_err(|e| DbError::Query(e.to_string()))?
}

pub async fn execute_query_full(profile: &ConnectionProfile, sql: &str) -> Result<QueryResult> {
    let (host, port, user, pass) = conn_params(profile);
    let sql = sql.to_string();
    tokio::task::spawn_blocking(move || {
        let sess = DpiSession::connect(&host, port, &user, &pass)?;
        sess.execute(&sql, usize::MAX / 4, usize::MAX / 4)
    })
    .await
    .map_err(|e| DbError::Query(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_and_dmgeo2_helpers_work_without_installed_dm8() {
        assert!(!candidate_library_names().is_empty());
        let status = probe_client_library();
        if !status.available {
            assert!(status.message.contains("DM8_CLIENT_PATH"));
        }
        assert_eq!(dmgeo2_as_wkt_expr("geom"), "DMGEO2.ST_ASTEXT(\"geom\")");
        assert!(list_tables_sql("gis_owner").contains("OWNER = 'GIS_OWNER'"));
    }
}
