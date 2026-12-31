//! Tabular file → relational table import (CSV / TSV / TXT / XLSX / XLSM / ODS / JSON).
//!
//! Uses bundled GDAL/OGR so that legacy code pages (GBK/CP936, GB18030, BIG5, ...)
//! and Excel workbooks are decoded with an explicit, user-selectable source encoding
//! before rows are inserted into the target database table.

use std::path::Path;

use serde_json::Value;
use storage_core::{ConnectionProfile, DatabaseEngine};

/// User-selectable source encodings for tabular imports.
pub const ENCODING_OPTIONS: &[(&str, &str)] = &[
    ("AUTO", "自动识别（UTF-8 / BOM / GDAL 默认）"),
    ("UTF-8", "UTF-8"),
    ("CP936", "GBK / CP936（简体中文）"),
    ("GB18030", "GB18030"),
    ("BIG5", "BIG5 / CP950（繁体中文）"),
    ("CP1252", "Windows-1252（西欧）"),
    ("CP1251", "Windows-1251（西里尔）"),
    ("ISO-8859-1", "ISO-8859-1 / Latin-1"),
    ("CP932", "Shift-JIS / CP932（日文）"),
    ("CP949", "EUC-KR / CP949（韩文）"),
    ("ASCII", "ASCII"),
];

pub const IMPORT_FILE_FILTERS: &[(&str, &[&str])] = &[
    ("表格与数据文件", &["csv", "tsv", "txt", "xlsx", "xlsm", "ods", "json", "geojson"]),
];

#[derive(Debug, Clone)]
pub struct ImportResult {
    pub table: String,
    pub inserted_rows: usize,
    pub columns: Vec<String>,
}

/// Builds GDAL `-oo` open options for a tabular source.
/// GDAL 3.12 CSV driver only accepts UTF-8 and named SEPARATOR values
/// (COMMA / SEMICOLON / TAB / PIPE); legacy encodings are transcoded beforehand.
pub fn gdal_open_options(path: &str, encoding: &str, delimiter: &str) -> Vec<String> {
    let mut options = Vec::new();
    let ext = Path::new(path).extension().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
    if matches!(ext.as_str(), "csv" | "tsv" | "txt") {
        options.push("HEADERS=YES".to_string());
        options.push("AUTODETECT_TYPE=NO".to_string());
        let sep = match normalize_custom_delimiter(delimiter).ok().as_deref() {
            Some("\t") => "TAB",
            Some("|") => "PIPE",
            Some(";") => "SEMICOLON",
            Some(" ") => "SPACE",
            // Custom/multi-character delimiters are rewritten to comma CSV in staging.
            _ => "COMMA",
        };
        options.push(format!("SEPARATOR={sep}"));
    }
    let _ = encoding;
    options
}

/// Normalizes a user-entered delimiter (supports `\t` escape and named options).
pub fn normalize_custom_delimiter(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let value = match trimmed.to_ascii_uppercase().as_str() {
        "TAB" | "\\T" | "\\t" => "\t".to_string(),
        "COMMA" => ",".to_string(),
        "SEMICOLON" => ";".to_string(),
        "PIPE" => "|".to_string(),
        "SPACE" => " ".to_string(),
        _ => trimmed.replace("\\t", "\t"),
    };
    if value.is_empty() {
        return Err("分隔符不能为空".into());
    }
    if value.chars().count() > 8 {
        return Err("分隔符长度不能超过 8 个字符".into());
    }
    Ok(value)
}

/// Rewrites a custom-delimited text table into RFC-4180 comma CSV consumed by GDAL.
pub fn rewrite_delimited_text_to_comma_csv(text: &str, delimiter: &str) -> String {
    let delim = match normalize_custom_delimiter(delimiter) {
        Ok(d) if d.chars().count() == 1 && matches!(d.as_str(), "," | ";" | "\t" | "|" | " ") => return text.to_string(),
        Ok(d) => d,
        Err(_) => return text.to_string(),
    };
    let delim_chars: Vec<char> = delim.chars().collect();
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let mut first_field_in_line = true;
    while i < chars.len() {
        let mut field = String::new();
        if chars[i] == '"' {
            i += 1;
            while i < chars.len() {
                if chars[i] == '"' {
                    if i + 1 < chars.len() && chars[i + 1] == '"' {
                        field.push('"');
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                field.push(chars[i]);
                i += 1;
            }
            // Consume trailing characters until delimiter or newline.
            while i < chars.len() && chars[i] != '\n' && chars[i] != '\r'
                && !chars[i..].starts_with(&delim_chars[..]) {
                i += 1;
            }
        } else {
            while i < chars.len() && chars[i] != '\n' && chars[i] != '\r'
                && !chars[i..].starts_with(&delim_chars[..]) {
                field.push(chars[i]);
                i += 1;
            }
        }
        if !first_field_in_line {
            out.push(',');
        }
        first_field_in_line = false;
        if field.contains(',') || field.contains('"') || field.contains('\n') || field.contains('\r') {
            out.push('"');
            out.push_str(&field.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(&field);
        }
        if i < chars.len() && chars[i..].starts_with(&delim_chars[..]) {
            i += delim_chars.len();
            continue;
        }
        if i < chars.len() && chars[i] == '\r' {
            out.push('\r');
            i += 1;
        }
        if i < chars.len() && chars[i] == '\n' {
            out.push('\n');
            i += 1;
        }
        first_field_in_line = true;
    }
    out
}

/// Maps canonical import encoding codes to WHATWG/encoding_rs labels.
pub fn encoding_rs_label(encoding: &str) -> Option<&'static str> {
    match normalize_encoding(encoding).as_str() {
        "UTF-8" => Some("utf-8"),
        "CP936" => Some("gbk"),
        "GB18030" => Some("gb18030"),
        "CP950" => Some("big5"),
        "CP1252" => Some("windows-1252"),
        "CP1251" => Some("windows-1251"),
        "ISO-8859-1" => Some("windows-1252"),
        "CP932" => Some("shift_jis"),
        "CP949" => Some("euc-kr"),
        "ASCII" => Some("windows-1252"),
        _ => None,
    }
}

/// Decodes legacy-encoded tabular text to UTF-8 with strict replacement check.
pub fn decode_tabular_text(bytes: &[u8], encoding: &str) -> Result<String, String> {
    let label = encoding_rs_label(encoding).ok_or_else(|| format!("不支持的文件编码：{encoding}"))?;
    let encoding_obj = encoding_rs::Encoding::for_label(label.as_bytes())
        .ok_or_else(|| format!("无法解析文件编码：{encoding}"))?;
    let (cow, _, had_errors) = encoding_obj.decode(bytes);
    if had_errors {
        return Err(format!("文件包含无法按 {encoding} 解码的字节，请确认源文件编码。"));
    }
    Ok(cow.into_owned())
}

/// Transcodes a text tabular source to a UTF-8 staging file when needed.
/// Returns the path GDAL should read and the resolved encoding label.
pub fn stage_utf8_source(
    file_path: &str,
    encoding: &str,
    delimiter: &str,
    temp_dir: &Path,
) -> Result<(String, String), String> {
    let ext = Path::new(file_path).extension().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
    if !matches!(ext.as_str(), "csv" | "tsv" | "txt") {
        return Ok((file_path.to_string(), "UTF-8（二进制/Unicode 工作簿）".to_string()));
    }
    let bytes = std::fs::read(file_path).map_err(|e| format!("读取文件失败：{e}"))?;
    let selected = normalize_encoding(encoding);
    let utf8 = if selected == "AUTO" || selected.is_empty() {
        if let Ok(text) = String::from_utf8(bytes.clone()) {
            text
        } else {
            // Common Chinese legacy CSV export without declaration: try GB18030, then Windows-1252.
            decode_tabular_text(&bytes, "GB18030")
                .or_else(|_| decode_tabular_text(&bytes, "CP1252"))
                .map_err(|e| format!("无法自动识别文本编码：{e}；请手动指定源文件编码。"))?
        }
    } else {
        decode_tabular_text(&bytes, &selected)?
    };
    let normalized_delim = normalize_custom_delimiter(delimiter)?;
    let staged_text = rewrite_delimited_text_to_comma_csv(&utf8, &normalized_delim);
    let staged = temp_dir.join("utf8_source.csv");
    std::fs::write(&staged, staged_text.as_bytes()).map_err(|e| e.to_string())?;
    let resolved = if selected == "AUTO" || selected.is_empty() { "AUTO（已转码为 UTF-8）" } else { selected.as_str() };
    Ok((staged.display().to_string(), resolved.to_string()))
}

pub fn normalize_encoding(value: &str) -> String {
    let upper = value.trim().to_ascii_uppercase().replace('_', "-");
    match upper.as_str() {
        "GBK" | "CP936" | "936" | "WINDOWS-936" | "MS936" => "CP936",
        "GB2312" => "CP936",
        "UTF8" | "UTF-8-SIG" => "UTF-8",
        "BIG5" | "CP950" => "CP950",
        "SHIFT-JIS" | "SJIS" | "CP932" => "CP932",
        "EUC-KR" | "CP949" => "CP949",
        "LATIN1" | "ISO8859-1" => "ISO-8859-1",
        "WINDOWS-1252" | "CP1252" => "CP1252",
        "WINDOWS-1251" | "CP1251" => "CP1251",
        _ => return upper,
    }
    .to_string()
}

pub fn quote_identifier(name: &str) -> String {
    let escaped = name.replace('"', "\"\"");
    format!("\"{escaped}\"")
}

pub fn quote_literal(value: &str) -> String {
    let escaped = value.replace('\'', "''");
    format!("'{escaped}'")
}

pub fn infer_column_type(values: &[String]) -> &'static str {
    let mut has_int = false;
    let mut has_real = false;
    let mut has_text = false;
    for value in values {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.parse::<i64>().is_ok() {
            has_int = true;
        } else if trimmed.parse::<f64>().is_ok() {
            has_real = true;
        } else {
            has_text = true;
        }
    }
    if has_text {
        "TEXT"
    } else if has_real {
        "REAL"
    } else if has_int {
        "INTEGER"
    } else {
        "TEXT"
    }
}

/// Extracts ordered column names and string cell values from an OGR GeoJSON export.
pub fn parse_geojson_rows(json: &str) -> Result<(Vec<String>, Vec<Vec<String>>), String> {
    let root: Value = serde_json::from_str(json).map_err(|e| format!("GDAL 输出 JSON 解析失败：{e}"))?;
    let features = root.get("features").and_then(Value::as_array)
        .ok_or_else(|| "GDAL 输出不是 FeatureCollection".to_string())?;
    let mut columns: Vec<String> = Vec::new();
    for feature in features {
        let props = feature.get("properties").and_then(Value::as_object)
            .ok_or_else(|| "要素缺少 properties".to_string())?;
        for key in props.keys() {
            if !columns.iter().any(|existing| existing == key) {
                columns.push(key.clone());
            }
        }
    }
    let mut rows: Vec<Vec<String>> = Vec::with_capacity(features.len());
    for feature in features {
        let props = feature.get("properties").and_then(Value::as_object)
            .ok_or_else(|| "要素缺少 properties".to_string())?;
        let row = columns.iter().map(|key| match props.get(key) {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => s.clone(),
            Some(other) => other.to_string(),
        }).collect();
        rows.push(row);
    }
    Ok((columns, rows))
}

fn qualified_table(schema: &str, table: &str) -> String {
    if schema.is_empty() {
        table.to_string()
    } else {
        format!("{schema}.{table}")
    }
}

/// Imports a local CSV/TSV/TXT/XLSX/XLSM/ODS/JSON file into a relational table.
pub async fn import_tabular_file(
    profile: &ConnectionProfile,
    file_path: &str,
    encoding: &str,
    delimiter: &str,
    schema: &str,
    table: &str,
    create_table: bool,
) -> Result<ImportResult, String> {
    if !Path::new(file_path).is_file() {
        return Err(format!("文件不存在：{file_path}"));
    }
    let table = table.trim();
    if table.is_empty() {
        return Err("目标表名不能为空".into());
    }
    let temp_dir = std::env::temp_dir().join(format!("dbstudio-table-import-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&temp_dir).map_err(|e| e.to_string())?;
    let staging = temp_dir.join("rows.geojson");
    let (gdal_source, _resolved_encoding) = stage_utf8_source(file_path, encoding, delimiter, &temp_dir)?;
    let mut args = vec![
        "-f".to_string(), "GeoJSON".to_string(),
        "-lco".to_string(), "RFC7946=YES".to_string(),
    ];
    for opt in gdal_open_options(&gdal_source, encoding, delimiter) {
        args.push("-oo".to_string());
        args.push(opt);
    }
    args.push(staging.display().to_string());
    args.push(gdal_source);
    let converted = gis_core::gdal_ffi::gdal_run_utility("ogr2ogr", &args).map_err(|e| e.to_string());
    let result = match converted {
        Ok(_) => import_staged_geojson(profile, &staging, schema, table, create_table).await,
        Err(err) => Err(format!("文件读取或编码解码失败：{err}")),
    };
    let _ = std::fs::remove_dir_all(&temp_dir);
    result
}

async fn import_staged_geojson(
    profile: &ConnectionProfile,
    staging: &Path,
    schema: &str,
    table: &str,
    create_table: bool,
) -> Result<ImportResult, String> {
    let json = std::fs::read_to_string(staging).map_err(|e| e.to_string())?;
    let (columns, rows) = parse_geojson_rows(&json)?;
    if columns.is_empty() {
        return Err("文件未识别到表头或字段".into());
    }
    let full_table = qualified_table(schema, table);
    let quoted_table = if schema.is_empty() {
        quote_identifier(table)
    } else {
        format!("{}.{}", quote_identifier(schema), quote_identifier(table))
    };
    if create_table {
        let col_defs: Vec<String> = columns.iter().enumerate().map(|(idx, col)| {
            let values: Vec<String> = rows.iter().filter_map(|r| r.get(idx).cloned()).collect();
            format!("{} {}", quote_identifier(col), infer_column_type(&values))
        }).collect();
        let ddl = format!("CREATE TABLE {} ({})", quoted_table, col_defs.join(", "));
        db_core::execute_query(profile, &ddl, 1).await.map_err(|e| format!("新建表失败：{e}"))?;
    }
    let col_list = columns.iter().map(|c| quote_identifier(c)).collect::<Vec<_>>().join(", ");
    let mut inserted = 0usize;
    for batch in rows.chunks(200) {
        let values = batch.iter().map(|row| {
            let cells = row.iter().map(|cell| {
                if cell.is_empty() { "NULL".to_string() } else { quote_literal(cell) }
            }).collect::<Vec<_>>().join(", ");
            format!("({cells})")
        }).collect::<Vec<_>>().join(", ");
        let sql = format!("INSERT INTO {quoted_table} ({col_list}) VALUES {values}");
        db_core::execute_query(profile, &sql, 1).await
            .map_err(|e| format!("向 {full_table} 写入第 {}–{} 行失败：{e}", inserted + 1, inserted + batch.len()))?;
        inserted += batch.len();
    }
    Ok(ImportResult {
        table: full_table,
        inserted_rows: inserted,
        columns,
    })
}

/// Quote helper for engine-specific identifier characters (MySQL backticks vs standard double quotes).
pub fn quote_identifier_for_engine(name: &str, engine: DatabaseEngine) -> String {
    match engine {
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb | DatabaseEngine::Doris | DatabaseEngine::Starrocks
        | DatabaseEngine::Tidb | DatabaseEngine::Oceanbase => format!("`{}`", name.replace('`', "``")),
        DatabaseEngine::Sqlserver => format!("[{}]", name.replace(']', "]]")),
        _ => quote_identifier(name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_legacy_encoding_aliases() {
        assert_eq!(normalize_encoding("gbk"), "CP936");
        assert_eq!(normalize_encoding("GB2312"), "CP936");
        assert_eq!(normalize_encoding("utf-8-sig"), "UTF-8");
        assert_eq!(normalize_encoding("Shift_JIS"), "CP932");
        assert_eq!(normalize_encoding("latin1"), "ISO-8859-1");
    }

    #[test]
    fn builds_gdal_open_options_with_named_separator() {
        let opts = gdal_open_options("data.csv", "gbk", ";");
        assert!(opts.contains(&"SEPARATOR=SEMICOLON".to_string()));
        assert!(opts.contains(&"HEADERS=YES".to_string()));
        assert!(!opts.iter().any(|o| o.starts_with("ENCODING=")));
        assert!(!gdal_open_options("data.xlsx", "AUTO", ",").iter().any(|o| o.starts_with("SEPARATOR=")));
    }

    #[test]
    fn transcodes_gbk_text_and_stages_utf8_source() {
        let gbk = b"\xc3\xfb\xb3\xc6,city\r\n\xb3\xc9\xb6\xbc,1\r\n";
        assert_eq!(decode_tabular_text(gbk, "CP936").unwrap(), "名称,city\r\n成都,1\r\n");
        assert!(decode_tabular_text(&[0xff, 0xfe, 0x80], "UTF-8").is_err());
        let dir = std::env::temp_dir().join(format!("dbstudio-tfi-unit-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let csv = dir.join("legacy.csv");
        std::fs::write(&csv, gbk).unwrap();
        let (staged, label) = stage_utf8_source(csv.to_str().unwrap(), "GBK", ",", &dir).unwrap();
        assert_eq!(label, "CP936");
        assert_eq!(std::fs::read_to_string(staged).unwrap(), "名称,city\r\n成都,1\r\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rewrites_custom_delimiter_to_comma_csv() {
        assert_eq!(normalize_custom_delimiter("\\t").unwrap(), "\t");
        assert_eq!(normalize_custom_delimiter("||").unwrap(), "||");
        assert!(normalize_custom_delimiter("").is_err());
        let input = "名称||city\r\n\"成都||市\"||1\r\n绵阳||2\r\n";
        let csv = rewrite_delimited_text_to_comma_csv(input, "||");
        assert_eq!(csv, "名称,city\r\n成都||市,1\r\n绵阳,2\r\n");
    }

    #[test]
    fn parses_geojson_rows_with_missing_columns_and_escapes_sql() {
        let json = r#"{"type":"FeatureCollection","features":[
          {"properties":{"名称":"成都","note":"it's ok"}},
          {"properties":{"名称":"绵阳","extra":42}}
        ]}"#;
        let (cols, rows) = parse_geojson_rows(json).unwrap();
        assert_eq!(cols, vec!["名称", "note", "extra"]);
        assert_eq!(rows[0], vec!["成都".to_string(), "it's ok".to_string(), String::new()]);
        assert_eq!(rows[1], vec!["绵阳".to_string(), String::new(), "42".to_string()]);
        assert_eq!(quote_literal("it's ok"), "'it''s ok'");
        assert_eq!(quote_identifier("a\"b"), "\"a\"\"b\"");
    }

    #[test]
    fn infers_column_types() {
        assert_eq!(infer_column_type(&["1".into(), "2".into()]), "INTEGER");
        assert_eq!(infer_column_type(&["1".into(), "2.5".into()]), "REAL");
        assert_eq!(infer_column_type(&["1".into(), "成都".into()]), "TEXT");
    }

    #[test]
    fn quotes_identifiers_per_engine() {
        assert_eq!(quote_identifier_for_engine("t", DatabaseEngine::Mysql), "`t`");
        assert_eq!(quote_identifier_for_engine("t", DatabaseEngine::Sqlserver), "[t]");
        assert_eq!(quote_identifier_for_engine("t", DatabaseEngine::Postgres), "\"t\"");
    }

    /// Live regression: CSV → relational table with explicit GBK/CP936 encoding.
    /// Run with: cargo test -p app-native --bin db-studio-next -- --ignored table_file_import
    #[tokio::test]
    #[ignore = "requires local PostGIS Docker container"]
    async fn live_import_gbk_csv_into_postgis_table() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
        let env_text = std::fs::read_to_string(root.join("docker/.env")).unwrap_or_default();
        let env: std::collections::BTreeMap<String, String> = env_text.lines()
            .filter_map(|line| line.split_once('=').map(|(k, v)| (k.trim().to_string(), v.trim().to_string())))
            .collect();
        let port = env.get("DBSTUDIO_POSTGIS_PORT").and_then(|v| v.parse().ok()).unwrap_or(25432);
        let now = chrono::Utc::now();
        let profile = ConnectionProfile {
            id: "live-table-import".into(),
            name: "Live Table Import".into(),
            engine: DatabaseEngine::Postgres,
            host: Some("127.0.0.1".into()),
            port: Some(port),
            database: Some(env.get("DBSTUDIO_PG_DATABASE").cloned().unwrap_or_else(|| "dbstudio_test".into())),
            user: Some(env.get("DBSTUDIO_PG_USER").cloned().unwrap_or_else(|| "dbstudio".into())),
            password: Some(env.get("DBSTUDIO_PG_PASSWORD").cloned().unwrap_or_default()),
            path: None, uri: None, encrypt: None, trust_server_certificate: None,
            ssl: false, tls_mode: storage_core::TlsMode::Disable,
            tls_ca_pem: None, tls_client_cert_pem: None, tls_client_key_pem: None, tls_client_key_passphrase: None,
            read_only: false, ssh: None, service_name: None,
            created_at: now, updated_at: now,
        };
        let dir = std::env::temp_dir().join(format!("dbstudio-tfi-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let csv = dir.join("cities_gbk.csv");
        // "名称,city\r\n成都,1\r\n绵阳,2\r\n" encoded in GBK/CP936.
        let mut bytes = b"\xc3\xfb\xb3\xc6,city\r\n".to_vec();
        bytes.extend_from_slice(b"\xb3\xc9\xb6\xbc,1\r\n");
        bytes.extend_from_slice(b"\xc3\xe0\xd1\xf4,2\r\n");
        std::fs::write(&csv, &bytes).unwrap();
        let table = format!("tfi_live_{}", uuid::Uuid::new_v4().simple());
        let result = import_tabular_file(&profile, csv.to_str().unwrap(), "CP936", ",", "public", &table, true)
            .await.expect("GBK CSV import must succeed");
        assert_eq!(result.inserted_rows, 2);
        assert_eq!(result.columns, vec!["名称", "city"]);
        let queried = db_core::execute_query(&profile, &format!("SELECT \"名称\", city FROM public.{table} ORDER BY city"), 10)
            .await.expect("select imported rows");
        assert_eq!(queried.rows.len(), 2);
        assert_eq!(queried.rows[0].get("名称").and_then(Value::as_str), Some("成都"));
        assert_eq!(queried.rows[1].get("名称").and_then(Value::as_str), Some("绵阳"));
        let _ = db_core::execute_query(&profile, &format!("DROP TABLE IF EXISTS public.{table}"), 1).await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    #[ignore = "requires local PostGIS Docker container"]
    async fn live_import_custom_delimiter_csv_into_postgis_table() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
        let env_text = std::fs::read_to_string(root.join("docker/.env")).unwrap_or_default();
        let env: std::collections::BTreeMap<String, String> = env_text.lines()
            .filter_map(|line| line.split_once('=').map(|(k, v)| (k.trim().to_string(), v.trim().to_string())))
            .collect();
        let port = env.get("DBSTUDIO_POSTGIS_PORT").and_then(|v| v.parse().ok()).unwrap_or(25432);
        let now = chrono::Utc::now();
        let profile = ConnectionProfile {
            id: "live-table-import-custom".into(),
            name: "Live Table Import Custom".into(),
            engine: DatabaseEngine::Postgres,
            host: Some("127.0.0.1".into()),
            port: Some(port),
            database: Some(env.get("DBSTUDIO_PG_DATABASE").cloned().unwrap_or_else(|| "dbstudio_test".into())),
            user: Some(env.get("DBSTUDIO_PG_USER").cloned().unwrap_or_else(|| "dbstudio".into())),
            password: Some(env.get("DBSTUDIO_PG_PASSWORD").cloned().unwrap_or_default()),
            path: None, uri: None, encrypt: None, trust_server_certificate: None,
            ssl: false, tls_mode: storage_core::TlsMode::Disable,
            tls_ca_pem: None, tls_client_cert_pem: None, tls_client_key_pem: None, tls_client_key_passphrase: None,
            read_only: false, ssh: None, service_name: None,
            created_at: now, updated_at: now,
        };
        let dir = std::env::temp_dir().join(format!("dbstudio-tfi-custom-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let csv = dir.join("custom.csv");
        std::fs::write(&csv, "city||note\r\n成都||\"a||b\"\r\n绵阳||ok\r\n").unwrap();
        let table = format!("tfi_custom_{}", uuid::Uuid::new_v4().simple());
        let result = import_tabular_file(&profile, csv.to_str().unwrap(), "UTF-8", "||", "public", &table, true)
            .await.expect("custom delimiter CSV import must succeed");
        assert_eq!(result.inserted_rows, 2);
        assert_eq!(result.columns, vec!["city", "note"]);
        let queried = db_core::execute_query(&profile, &format!("SELECT city, note FROM public.{table} ORDER BY city"), 10)
            .await.expect("select imported rows");
        assert_eq!(queried.rows[0].get("city").and_then(Value::as_str), Some("成都"));
        assert_eq!(queried.rows[0].get("note").and_then(Value::as_str), Some("a||b"));
        let _ = db_core::execute_query(&profile, &format!("DROP TABLE IF EXISTS public.{table}"), 1).await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
