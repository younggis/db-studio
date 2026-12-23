//! Real database <-> vector file GIS exchange builders powered by GDAL/OGR.

use std::collections::{BTreeMap, BTreeSet};

use gis_core::gdal_ffi::GdalVectorTranslateRequest;
use storage_core::{ConnectionProfile, DatabaseEngine};

fn conn_value(v: &str) -> String {
    let escaped = v.replace('\\', "\\\\").replace('\'', "\\'");
    format!("'{escaped}'")
}

fn unquoted_or_simple(v: &str) -> String {
    if v.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !v.is_empty() {
        v.to_string()
    } else {
        conn_value(v)
    }
}

fn pg_conn(profile: &ConnectionProfile, schema: &str) -> String {
    let host = profile.host.as_deref().unwrap_or("127.0.0.1");
    let port = profile.port.unwrap_or(5432);
    let db = profile.database.as_deref().unwrap_or("postgres");
    let user = profile.user.as_deref().unwrap_or("postgres");
    let pass = profile.password.as_deref().unwrap_or("");
    let mut c = format!(
        "PG:host={} port={} dbname={} user={} password={}",
        unquoted_or_simple(host),
        port,
        unquoted_or_simple(db),
        unquoted_or_simple(user),
        unquoted_or_simple(pass)
    );
    if !schema.trim().is_empty() {
        c.push_str(&format!(" active_schema={}", unquoted_or_simple(schema.trim())));
    }
    c
}

fn mysql_conn(profile: &ConnectionProfile, database: &str) -> String {
    let host = profile.host.as_deref().unwrap_or("127.0.0.1");
    let port = profile.port.unwrap_or(3306);
    let user = profile.user.as_deref().unwrap_or("root");
    let pass = profile.password.as_deref().unwrap_or("");
    format!(
        "MySQL:{},host={},port={},user={},password={}",
        database,
        host,
        port,
        user,
        pass
    )
}

pub fn split_qualified_name(spec: &str) -> (Option<String>, String) {
    let t = spec.trim();
    if let Some((s, n)) = t.rsplit_once('.') {
        (Some(s.trim().to_string()), n.trim().to_string())
    } else {
        (None, t.to_string())
    }
}

/// Parses free-form field mapping tokens:
///   `old=new` rename, `-field` / `!field` drop field, `field` keep alias as-is.
/// Separators: comma, semicolon, newline.
pub fn field_mapping_parts(mapping: &str) -> (BTreeMap<String, String>, BTreeSet<String>) {
    let mut renames = BTreeMap::new();
    let mut excludes = BTreeSet::new();
    for raw in mapping.split(|c| c == ',' || c == ';' || c == '\n' || c == '\r') {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        if let Some(rest) = token.strip_prefix('-').or_else(|| token.strip_prefix('!')) {
            let name = rest.trim();
            if !name.is_empty() {
                excludes.insert(name.to_string());
            }
        } else if let Some((old, new)) = token.split_once('=') {
            let (old, new) = (old.trim(), new.trim());
            if !old.is_empty() && !new.is_empty() {
                renames.insert(old.to_string(), new.to_string());
            }
        }
    }
    (renames, excludes)
}

pub fn field_mapping_changed(mapping: &str) -> bool {
    let (r, e) = field_mapping_parts(mapping);
    !r.is_empty() || !e.is_empty()
}

fn sql_ident(engine: DatabaseEngine, name: &str) -> String {
    match engine {
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
            format!("`{}`", name.replace('`', "``"))
        }
        _ => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

fn qualified_sql_table(engine: DatabaseEngine, schema: &str, table: &str) -> String {
    match engine {
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
            if schema.trim().is_empty() {
                sql_ident(engine, table)
            } else {
                format!("{}.{}", sql_ident(engine, schema), sql_ident(engine, table))
            }
        }
        DatabaseEngine::Sqlite => sql_ident(engine, table),
        _ => {
            if schema.trim().is_empty() {
                sql_ident(engine, table)
            } else {
                format!("{}.{}", sql_ident(engine, schema), sql_ident(engine, table))
            }
        }
    }
}

pub fn build_select_sql(
    engine: DatabaseEngine,
    schema: &str,
    table: &str,
    fields: &[String],
    mapping: &str,
    geometry_column: Option<&str>,
) -> String {
    build_select_sql_with_cast(engine, schema, table, fields, mapping, geometry_column, &BTreeSet::new())
}

fn build_select_sql_with_cast(
    engine: DatabaseEngine,
    schema: &str,
    table: &str,
    fields: &[String],
    mapping: &str,
    geometry_column: Option<&str>,
    cast_text_fields: &BTreeSet<String>,
) -> String {
    let (renames, excludes) = field_mapping_parts(mapping);
    let from = qualified_sql_table(engine, schema, table);
    if renames.is_empty() && excludes.is_empty() && cast_text_fields.is_empty() {
        return format!("SELECT * FROM {from}");
    }
    let mut exprs: Vec<String> = Vec::new();
    for f in fields {
        if excludes.contains(f) {
            continue;
        }
        let target = renames.get(f).map(|s| s.as_str()).unwrap_or(f.as_str());
        let widen = cast_text_fields.contains(f);
        if widen {
            // MySQL's GDAL driver may connect with a byte-counting charset; widen text
            // fields so multi-byte UTF-8 values are never truncated/rejected.
            exprs.push(format!(
                "CAST({} AS CHARACTER(255)) AS {}",
                sql_ident(engine, f),
                sql_ident(engine, target)
            ));
        } else if target == f {
            exprs.push(sql_ident(engine, f));
        } else {
            exprs.push(format!("{} AS {}", sql_ident(engine, f), sql_ident(engine, target)));
        }
    }
    if let Some(g) = geometry_column.filter(|g| !g.trim().is_empty()) {
        if !exprs.iter().any(|e| e.contains(g)) {
            exprs.push(sql_ident(engine, g.trim()));
        }
    }
    if exprs.is_empty() {
        exprs.push("*".into());
    }
    format!("SELECT {} FROM {from}", exprs.join(", "))
}

/// Splits a command-line-like fragment supporting single/double quotes.
pub fn split_shell_words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else if c == '\\' && q == '"' {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                } else {
                    cur.push(c);
                }
            }
            None => {
                if c == '\'' || c == '"' {
                    quote = Some(c);
                } else if c.is_whitespace() {
                    if !cur.is_empty() {
                        out.push(std::mem::take(&mut cur));
                    }
                } else {
                    cur.push(c);
                }
            }
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

pub fn parse_creation_options(text: &str) -> Vec<String> {
    let mut args = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('-') {
            args.extend(split_shell_words(line));
        } else {
            args.push("-lco".into());
            args.push(line.to_string());
        }
    }
    args
}

pub fn parse_extra_args(text: &str) -> Vec<String> {
    let mut args = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        args.extend(split_shell_words(line));
    }
    args
}

#[derive(Debug, Clone)]
pub struct FieldMappingSpec {
    pub source: String,
    pub target: String,
    pub include: bool,
    pub target_type: Option<String>,
    pub target_width: Option<u32>,
}

fn field_type_cast(target_type: &str) -> Result<&'static str, String> {
    match target_type {
        "string" => Ok("character"),
        "integer" => Ok("integer"),
        "integer64" => Ok("bigint"),
        "real" => Ok("float"),
        "date" => Ok("date"),
        "time" => Ok("time"),
        "datetime" => Ok("timestamp"),
        other => Err(format!("目标字段类型不受支持：{other}")),
    }
}

fn ogr_quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Builds an OGR SQL projection from structured field mappings, matching the
/// web edition's `buildFieldProjectionSql` semantics (skip / rename / cast / width).
fn build_field_projection_sql(
    layer_name: &str,
    source_fields: &[String],
    source_string_fields: &[String],
    mappings: &[FieldMappingSpec],
    widen_string_width: Option<u32>,
) -> Result<Option<String>, String> {
    let mut by_source: BTreeMap<&str, &FieldMappingSpec> = BTreeMap::new();
    for mapping in mappings {
        if mapping.source.trim().is_empty() {
            return Err("字段映射的源字段不能为空".into());
        }
        if by_source.insert(mapping.source.as_str(), mapping).is_some() {
            return Err(format!("字段映射重复：{}", mapping.source));
        }
        if !source_fields.iter().any(|f| f == &mapping.source) {
            return Err(format!("源字段不存在：{}", mapping.source));
        }
        if mapping.include && mapping.target.trim().is_empty() {
            return Err(format!("目标字段名不能为空：{}", mapping.source));
        }
        if let Some(ref tt) = mapping.target_type {
            if !tt.trim().is_empty() {
                field_type_cast(tt.trim())?;
            }
        }
        if let Some(width) = mapping.target_width {
            if width == 0 || width > 10_485_760 {
                return Err(format!("字符长度必须为正整数：{}", mapping.source));
            }
        }
    }

    let included: Vec<&String> = source_fields
        .iter()
        .filter(|field| by_source.get(field.as_str()).map(|m| m.include).unwrap_or(true))
        .collect();
    let mut targets = BTreeSet::new();
    for field in &included {
        let target = by_source
            .get(field.as_str())
            .map(|m| m.target.trim())
            .filter(|t| !t.is_empty())
            .unwrap_or(field.as_str());
        let normalized = target.to_ascii_lowercase();
        if !targets.insert(normalized) {
            return Err(format!("目标字段名重复：{target}"));
        }
    }

    let has_changes = mappings.iter().any(|m| {
        !m.include
            || m.source != m.target.trim()
            || m.target_type.as_deref().map(|t| !t.trim().is_empty()).unwrap_or(false)
            || m.target_width.is_some()
    });
    let string_set: BTreeSet<&str> = source_string_fields.iter().map(|s| s.as_str()).collect();
    let has_widen = widen_string_width.is_some()
        && included.iter().any(|field| string_set.contains(field.as_str()));
    if !has_changes && !has_widen {
        return Ok(None);
    }

    let mut exprs = Vec::new();
    for field in included {
        let mapping = by_source.get(field.as_str()).copied();
        let target = mapping
            .map(|m| m.target.trim())
            .filter(|t| !t.is_empty())
            .unwrap_or(field.as_str());
        let source = ogr_quote_ident(field);
        let is_source_string = string_set.contains(field.as_str());
        let target_type = mapping
            .and_then(|m| m.target_type.as_deref())
            .map(str::trim)
            .filter(|t| !t.is_empty());
        let cast = if let Some(tt) = target_type {
            if tt == "string" {
                let width = mapping
                    .and_then(|m| m.target_width)
                    .or(widen_string_width)
                    .unwrap_or(255);
                format!("character({width})")
            } else {
                field_type_cast(tt)?.to_string()
            }
        } else if let Some(width) = mapping.and_then(|m| m.target_width) {
            if is_source_string {
                format!("character({width})")
            } else {
                String::new()
            }
        } else if let Some(width) = widen_string_width {
            if is_source_string {
                format!("character({width})")
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        let expression = if cast.is_empty() {
            source
        } else {
            format!("CAST({source} AS {cast})")
        };
        if target == field && cast.is_empty() {
            exprs.push(expression);
        } else {
            exprs.push(format!("{expression} AS {}", ogr_quote_ident(target)));
        }
    }
    if exprs.is_empty() {
        // All attribute fields omitted: keep the layer geometry so the dataset is still valid.
        exprs.push("*".into());
    }
    Ok(Some(format!(
        "SELECT {} FROM {}",
        exprs.join(", "),
        ogr_quote_ident(layer_name)
    )))
}

#[derive(Debug, Clone)]
pub struct ImportSpec {
    pub profile: ConnectionProfile,
    pub input_path: String,
    pub layer_name: String,
    pub source_fields: Vec<String>,
    pub source_string_fields: Vec<String>,
    pub target_table: String,
    pub import_mode: String,
    pub geom_col: String,
    pub encoding: String,
    pub src_crs: String,
    pub dst_crs: String,
    pub field_map: String,
    pub field_mappings: Vec<FieldMappingSpec>,
    pub gdal_options: String,
    pub extra_args: String,
    pub make_valid: bool,
}

pub fn build_import_request(spec: &ImportSpec) -> Result<GdalVectorTranslateRequest, String> {
    if spec.input_path.trim().is_empty() {
        return Err("请选择矢量文件".into());
    }
    let target = spec.target_table.trim();
    if target.is_empty() {
        return Err("请填写目标表（schema.table）".into());
    }
    let (schema_opt, table) = split_qualified_name(target);
    let schema = schema_opt.unwrap_or_default();
    let (driver, output_path) = match spec.profile.engine {
        DatabaseEngine::Postgres => {
            let schema_use = if schema.is_empty() { "public".to_string() } else { schema.clone() };
            ("PostgreSQL", pg_conn(&spec.profile, &schema_use))
        }
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
            let db = if schema.is_empty() {
                spec.profile.database.clone().unwrap_or_default()
            } else {
                schema.clone()
            };
            ("MySQL", mysql_conn(&spec.profile, &db))
        }
        other => {
            return Err(format!(
                "当前空间导入支持 PostgreSQL/PostGIS、MySQL/MariaDB，暂不支持 {}",
                other.display_name()
            ))
        }
    };
    let mut args = vec!["-f".into(), driver.into()];
    args.push("-nln".into());
    args.push(table.clone());
    if spec.profile.engine == DatabaseEngine::Postgres {
        argv_pair(&mut args, "-lco", "GEOMETRY_NAME", &spec.geom_col);
        argv_pair(&mut args, "-lco", "FID", "fid");
    } else if !spec.geom_col.trim().is_empty() {
        args.push("-lco".into());
        args.push(format!("GEOMETRY_NAME={}", spec.geom_col.trim()));
    }
    match spec.import_mode.as_str() {
        "append" => {
            args.push("-append".into());
        }
        "overwrite" => {
            args.push("-overwrite".into());
        }
        _ => {}
    }
    if spec.make_valid {
        args.push("-makevalid".into());
    }
    if !spec.src_crs.trim().is_empty() {
        args.push("-s_srs".into());
        args.push(spec.src_crs.trim().to_string());
    }
    if !spec.dst_crs.trim().is_empty() {
        args.push("-t_srs".into());
        args.push(spec.dst_crs.trim().to_string());
    }
    let text_set: BTreeSet<String> = spec.source_string_fields.iter().cloned().collect();
    let use_wide_cast = matches!(spec.profile.engine, DatabaseEngine::Mysql | DatabaseEngine::Mariadb);
    if !spec.field_mappings.is_empty() && !spec.source_fields.is_empty() {
        if let Some(sql) = build_field_projection_sql(
            &spec.layer_name,
            &spec.source_fields,
            &spec.source_string_fields,
            &spec.field_mappings,
            if use_wide_cast { Some(255) } else { None },
        )? {
            args.push("-sql".into());
            args.push(sql);
        }
    } else {
        let sql_needed = field_mapping_changed(&spec.field_map)
            || (use_wide_cast && !text_set.is_empty());
        if sql_needed && !spec.source_fields.is_empty() {
            let no_cast = BTreeSet::new();
            let sql = build_select_sql_with_cast(
                DatabaseEngine::Postgres,
                "",
                &spec.layer_name,
                &spec.source_fields,
                &spec.field_map,
                None,
                if use_wide_cast { &text_set } else { &no_cast },
            );
            args.push("-sql".into());
            args.push(sql);
        }
    }
    args.extend(parse_creation_options(&spec.gdal_options));
    args.extend(parse_extra_args(&spec.extra_args));
    let mut open_options = Vec::new();
    if !spec.encoding.trim().is_empty() {
        open_options.push(format!("ENCODING={}", spec.encoding.trim()));
    }
    Ok(GdalVectorTranslateRequest {
        input_path: spec.input_path.trim().to_string(),
        output_path,
        args,
        open_options,
        gdal_bin: None,
        env: BTreeMap::new(),
    })
}

fn argv_pair(args: &mut Vec<String>, flag: &str, key: &str, value: &str) {
    let v = value.trim();
    if !v.is_empty() {
        args.push(flag.into());
        args.push(format!("{key}={v}"));
    }
}

#[derive(Debug, Clone)]
pub struct ExportSpec {
    pub profile: ConnectionProfile,
    pub schema: String,
    pub table: String,
    pub attributes: Vec<String>,
    pub geometry_column: Option<String>,
    pub output_path: String,
    pub format_ext: String,
    pub out_layer: String,
    pub src_crs: String,
    pub dst_crs: String,
    pub encoding: String,
    pub field_map: String,
    pub gdal_options: String,
    pub extra_args: String,
}

pub fn build_export_request(spec: &ExportSpec) -> Result<GdalVectorTranslateRequest, String> {
    if spec.output_path.trim().is_empty() {
        return Err("请选择导出输出路径".into());
    }
    if spec.table.trim().is_empty() {
        return Err("请选择要导出的源表".into());
    }
    let schema = if spec.schema.trim().is_empty() {
        match spec.profile.engine {
            DatabaseEngine::Postgres => "public".to_string(),
            DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
                spec.profile.database.clone().unwrap_or_default()
            }
            DatabaseEngine::Sqlite => "main".to_string(),
            _ => String::new(),
        }
    } else {
        spec.schema.trim().to_string()
    };
    let input_path = match spec.profile.engine {
        DatabaseEngine::Postgres => pg_conn(&spec.profile, &schema),
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => mysql_conn(&spec.profile, &schema),
        DatabaseEngine::Sqlite => spec.profile.path.clone().ok_or_else(|| "SQLite 连接缺少文件路径".to_string())?,
        other => {
            return Err(format!(
                "当前空间导出支持 PostgreSQL/PostGIS、MySQL/MariaDB、SQLite，暂不支持 {}",
                other.display_name()
            ))
        }
    };
    let driver = crate::sql_drafts::gdal_driver_for_ext(&spec.format_ext);
    let mut args = vec!["-f".into(), driver.into()];
    if !spec.out_layer.trim().is_empty() {
        args.push("-nln".into());
        args.push(spec.out_layer.trim().to_string());
    }
    let sql = build_select_sql(
        spec.profile.engine,
        &schema,
        &spec.table,
        &spec.attributes,
        &spec.field_map,
        spec.geometry_column.as_deref(),
    );
    args.push("-sql".into());
    args.push(sql);
    if !spec.src_crs.trim().is_empty() {
        args.push("-s_srs".into());
        args.push(spec.src_crs.trim().to_string());
    }
    if !spec.dst_crs.trim().is_empty() {
        args.push("-t_srs".into());
        args.push(spec.dst_crs.trim().to_string());
    }
    if !spec.encoding.trim().is_empty()
        && matches!(driver, "ESRI Shapefile" | "MapInfo File" | "CSV")
    {
        args.push("-lco".into());
        args.push(format!("ENCODING={}", spec.encoding.trim()));
    }
    args.extend(parse_creation_options(&spec.gdal_options));
    args.extend(parse_extra_args(&spec.extra_args));
    Ok(GdalVectorTranslateRequest {
        input_path,
        output_path: spec.output_path.trim().to_string(),
        args,
        open_options: Vec::new(),
        gdal_bin: None,
        env: BTreeMap::new(),
    })
}

pub fn spatial_index_sql(
    engine: DatabaseEngine,
    schema: &str,
    table: &str,
    geom_col: &str,
) -> Option<String> {
    let geom = if geom_col.trim().is_empty() { "geom" } else { geom_col.trim() };
    match engine {
        DatabaseEngine::Postgres => {
            let sch = if schema.trim().is_empty() { "public" } else { schema };
            let idx = format!("idx_{}_{}_gist", table.replace('"', ""), geom.replace('"', ""));
            Some(format!(
                "CREATE INDEX IF NOT EXISTS \"{}\" ON \"{}\".\"{}\" USING GIST (\"{}\")",
                idx, sch, table, geom
            ))
        }
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
            let sch = schema.trim();
            let tbl = if sch.is_empty() {
                format!("`{}`", table)
            } else {
                format!("`{}`.`{}`", sch, table)
            };
            Some(format!(
                "ALTER TABLE {tbl} ADD SPATIAL INDEX `idx_{table}_spatial` (`{geom}`)"
            ))
        }
        _ => None,
    }
}

pub fn is_geometry_data_type(data_type: &str) -> bool {
    let t = data_type.to_ascii_lowercase();
    t.contains("geometry")
        || t.contains("geography")
        || matches!(
            t.as_str(),
            "point" | "linestring" | "polygon" | "multipoint" | "multilinestring" | "multipolygon" | "geometrycollection"
        )
}

fn sql_str_lit(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Best-effort spatial geometry column discovery for DB-backed exports.
pub async fn detect_geometry_column(
    profile: &ConnectionProfile,
    schema: &str,
    table: &str,
    columns: &[db_core::ColumnInfo],
) -> Option<String> {
    if let Some(c) = columns.iter().find(|c| is_geometry_data_type(&c.data_type)) {
        return Some(c.name.clone());
    }
    let sch = if schema.trim().is_empty() { "public" } else { schema.trim() };
    let query = match profile.engine {
        DatabaseEngine::Postgres => format!(
            "SELECT f_geometry_column AS g FROM geometry_columns WHERE f_table_schema={} AND f_table_name={} \
             UNION ALL SELECT f_geography_column AS g FROM geography_columns WHERE f_table_schema={} AND f_table_name={} LIMIT 1",
            sql_str_lit(sch),
            sql_str_lit(table),
            sql_str_lit(sch),
            sql_str_lit(table)
        ),
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => format!(
            "SELECT COLUMN_NAME AS g FROM information_schema.COLUMNS WHERE TABLE_SCHEMA={} AND TABLE_NAME={} \
             AND DATA_TYPE IN ('geometry','point','linestring','polygon','multipoint','multilinestring','multipolygon','geometrycollection') LIMIT 1",
            sql_str_lit(sch),
            sql_str_lit(table)
        ),
        DatabaseEngine::Sqlite => format!(
            "SELECT f_geometry_column AS g FROM geometry_columns WHERE f_table_name={} LIMIT 1",
            sql_str_lit(table)
        ),
        _ => return None,
    };
    if let Ok(qr) = db_core::execute_query(profile, &query, 1).await {
        if let Some(row) = qr.rows.first() {
            if let Some(v) = row.get("g").and_then(|v| v.as_str()) {
                if !v.trim().is_empty() {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

pub fn count_rows_sql(engine: DatabaseEngine, schema: &str, table: &str) -> String {
    let sch = schema.trim();
    let tbl = match engine {
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb if !sch.is_empty() => {
            format!("`{}`.`{}`", sch, table)
        }
        _ => {
            let q = qualified_sql_table(engine, sch, table);
            q
        }
    };
    format!("SELECT COUNT(*) AS n FROM {tbl}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn profile(engine: DatabaseEngine) -> ConnectionProfile {
        let now = Utc::now();
        ConnectionProfile {
            id: "p".into(),
            name: "p".into(),
            engine,
            host: Some("127.0.0.1".into()),
            port: Some(5432),
            database: Some("dbstudio_test".into()),
            user: Some("dbstudio".into()),
            password: Some("pw".into()),
            path: if engine == DatabaseEngine::Sqlite { Some("x.sqlite".into()) } else { None },
            uri: None,
            encrypt: None,
            trust_server_certificate: None,
            ssl: false,
            tls_mode: storage_core::TlsMode::Disable,
            tls_ca_pem: None,
            tls_client_cert_pem: None,
            tls_client_key_pem: None,
            tls_client_key_passphrase: None,
            read_only: false,
            ssh: None,
            service_name: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn builds_pg_import_with_mapping_gdal_and_proj_args() {
        let spec = ImportSpec {
            profile: profile(DatabaseEngine::Postgres),
            input_path: r"F:\temp\city_0125.shp".into(),
            layer_name: "city_0125".into(),
            source_fields: vec!["NAME".into(), "CODE".into()],
            source_string_fields: vec!["NAME".into(), "CODE".into()],
            target_table: "public.city_import".into(),
            import_mode: "overwrite".into(),
            geom_col: "geom".into(),
            encoding: "CP936".into(),
            src_crs: "EPSG:4326".into(),
            dst_crs: "EPSG:4326".into(),
            field_map: "NAME=district_name, -CODE".into(),
            field_mappings: Vec::new(),
            gdal_options: "PRECISION=NO\n-lco SPATIAL_INDEX=GIST".into(),
            extra_args: "--config OGR_SQLITE_SYNCHRONOUS OFF\n-where \"NAME IS NOT NULL\"".into(),
            make_valid: true,
        };
        let req = build_import_request(&spec).unwrap();
        assert!(req.input_path.ends_with("city_0125.shp"));
        assert!(req.output_path.starts_with("PG:") && req.output_path.contains("password=pw"));
        assert_eq!(req.open_options, vec!["ENCODING=CP936"]);
        assert!(req.args.windows(2).any(|w| w[0] == "-nln" && w[1] == "city_import"));
        assert!(req.args.contains(&"-overwrite".to_string()));
        assert!(req.args.contains(&"-makevalid".to_string()));
        assert!(req.args.contains(&"GEOMETRY_NAME=geom".to_string()));
        assert!(req.args.iter().any(|a| a.contains("district_name")));
        assert!(req.args.windows(2).any(|w| w[0] == "-lco" && w[1] == "PRECISION=NO"));
        assert!(req.args.windows(3).any(|w| w[0] == "--config" && w[1] == "OGR_SQLITE_SYNCHRONOUS"));
    }

    #[test]
    fn builds_structured_field_projection_with_skip_rename_and_cast() {
        let spec = ImportSpec {
            profile: profile(DatabaseEngine::Postgres),
            input_path: r"F:\temp\city_0125.shp".into(),
            layer_name: "source layer".into(),
            source_fields: vec!["名称".into(), "rank".into(), "note".into()],
            source_string_fields: vec!["名称".into(), "note".into()],
            target_table: "public.city_import".into(),
            import_mode: "create".into(),
            geom_col: "geom".into(),
            encoding: "".into(),
            src_crs: "".into(),
            dst_crs: "".into(),
            field_map: "".into(),
            field_mappings: vec![
                FieldMappingSpec { source: "名称".into(), target: "display name".into(), include: true, target_type: None, target_width: None },
                FieldMappingSpec { source: "rank".into(), target: "rank".into(), include: true, target_type: Some("integer64".into()), target_width: None },
                FieldMappingSpec { source: "note".into(), target: "note".into(), include: false, target_type: None, target_width: None },
            ],
            gdal_options: "".into(),
            extra_args: "".into(),
            make_valid: false,
        };
        let req = build_import_request(&spec).unwrap();
        let sql = req.args.iter().position(|a| a == "-sql").map(|i| req.args[i + 1].clone()).unwrap();
        assert_eq!(
            sql,
            r#"SELECT "名称" AS "display name", CAST("rank" AS bigint) AS "rank" FROM "source layer""#
        );
    }

    #[test]
    fn builds_mysql_and_export_sql() {
        let _ = profile(DatabaseEngine::Mysql);
        let spec = ExportSpec {
            profile: profile(DatabaseEngine::Postgres),
            schema: "public".into(),
            table: "city_import".into(),
            attributes: vec!["code".into(), "name".into()],
            geometry_column: Some("geom".into()),
            output_path: r"C:\tmp\out.gpkg".into(),
            format_ext: ".gpkg".into(),
            out_layer: "exported".into(),
            src_crs: "EPSG:4326".into(),
            dst_crs: "EPSG:4326".into(),
            encoding: "UTF-8".into(),
            field_map: "name=district".into(),
            gdal_options: "".into(),
            extra_args: "-where \"code IS NOT NULL\"".into(),
        };
        let req = build_export_request(&spec).unwrap();
        assert!(req.input_path.starts_with("PG:"));
        assert!(req.args.contains(&"GPKG".to_string()));
        let sql = req.args.iter().position(|a| a == "-sql").map(|i| req.args[i + 1].clone()).unwrap();
        assert!(sql.contains("\"name\" AS \"district\""));
        assert!(sql.contains("\"geom\""));
        assert!(!sql.contains("\"code\" AS"));
    }

    #[test]
    fn shell_split_and_mapping_helpers() {
        assert_eq!(split_shell_words("-where \"a b\" --config X Y"), vec!["-where", "a b", "--config", "X", "Y"]);
        assert_eq!(parse_creation_options("A=B\n-lco C=D"), vec!["-lco", "A=B", "-lco", "C=D"]);
        assert!(spatial_index_sql(DatabaseEngine::Postgres, "public", "roads", "geom").unwrap().contains("USING GIST"));
    }

    fn value_i64(v: Option<&serde_json::Value>) -> Option<i64> {
        v.and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_u64().map(|u| u as i64))
                .or_else(|| v.as_f64().map(|f| f as i64))
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
        })
    }

    fn load_env() -> BTreeMap<String, String> {
        let mut map = BTreeMap::new();
        for path in ["docker/.env", "../docker/.env", "../../docker/.env", "../../../docker/.env"] {
            if let Ok(content) = std::fs::read_to_string(path) {
                for line in content.lines() {
                    let t = line.trim();
                    if t.is_empty() || t.starts_with('#') { continue; }
                    if let Some((k, v)) = t.split_once('=') {
                        map.insert(k.trim().to_string(), v.trim().to_string());
                    }
                }
                break;
            }
        }
        map
    }

    fn live_profile(engine: DatabaseEngine, env: &BTreeMap<String, String>) -> ConnectionProfile {
        let now = Utc::now();
        match engine {
            DatabaseEngine::Postgres => ConnectionProfile {
                id: "live-pg".into(), name: "live-pg".into(), engine,
                host: Some("127.0.0.1".into()),
                port: Some(env.get("DBSTUDIO_POSTGIS_PORT").and_then(|v| v.parse().ok()).unwrap_or(25432)),
                database: Some(env.get("DBSTUDIO_PG_DATABASE").cloned().unwrap_or_else(|| "dbstudio_test".into())),
                user: Some(env.get("DBSTUDIO_PG_USER").cloned().unwrap_or_else(|| "dbstudio".into())),
                password: Some(env.get("DBSTUDIO_PG_PASSWORD").cloned().unwrap_or_default()),
                path: None, uri: None, encrypt: None, trust_server_certificate: None,
                ssl: false, tls_mode: storage_core::TlsMode::Disable,
                tls_ca_pem: None, tls_client_cert_pem: None, tls_client_key_pem: None, tls_client_key_passphrase: None,
                read_only: false, ssh: None, service_name: None, created_at: now, updated_at: now,
            },
            DatabaseEngine::Mysql => ConnectionProfile {
                id: "live-mysql".into(), name: "live-mysql".into(), engine,
                host: Some("127.0.0.1".into()),
                port: Some(env.get("MYSQL_PORT").and_then(|v| v.parse().ok()).unwrap_or(23306)),
                database: Some(env.get("MYSQL_DATABASE").cloned().unwrap_or_else(|| "dbstudio_test".into())),
                user: Some(env.get("MYSQL_USER").cloned().unwrap_or_else(|| "dbstudio".into())),
                password: Some(env.get("MYSQL_PASSWORD").cloned().unwrap_or_default()),
                path: None, uri: None, encrypt: None, trust_server_certificate: None,
                ssl: false, tls_mode: storage_core::TlsMode::Disable,
                tls_ca_pem: None, tls_client_cert_pem: None, tls_client_key_pem: None, tls_client_key_passphrase: None,
                read_only: false, ssh: None, service_name: None, created_at: now, updated_at: now,
            },
            _ => profile(engine),
        }
    }

    #[test]
    fn live_postgres_import_with_mapping_then_export_gpkg() {
        let input = r"F:\temp\city_0125.shp";
        if !std::path::Path::new(input).exists() {
            eprintln!("skip: missing {input}");
            return;
        }
        let env = load_env();
        let pg = live_profile(DatabaseEngine::Postgres, &env);
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let _ = db_core::execute_query(&pg, "DROP TABLE IF EXISTS public.gis_live_import", 1).await;
            let inspect = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                path: input.into(), open_options: vec!["ENCODING=CP936".into()], gdal_bin: None, env: BTreeMap::new(),
            }).expect("inspect shapefile");
            let layer = &inspect.layers[0];
            let fields: Vec<String> = layer.fields.iter().map(|f| f.name.clone()).collect();
            assert!(fields.iter().any(|f| f == "NAME"), "fields={fields:?}");

            let import = build_import_request(&ImportSpec {
                profile: pg.clone(),
                input_path: input.into(),
                layer_name: layer.name.clone(),
                source_fields: fields.clone(),
                source_string_fields: vec!["NAME".into(), "CODE".into()],
                target_table: "public.gis_live_import".into(),
                import_mode: "overwrite".into(),
                geom_col: "geom".into(),
                encoding: "CP936".into(),
                src_crs: "EPSG:4326".into(),
                dst_crs: "EPSG:4326".into(),
                field_map: "NAME=district_name, -CODE".into(),
                field_mappings: Vec::new(),
                gdal_options: "PRECISION=NO".into(),
                extra_args: "--config OGR_SQLITE_SYNCHRONOUS OFF".into(),
                make_valid: false,
            }).expect("build import request");
            gis_core::gdal_ffi::gdal_vector_translate(&import).expect("live import PG");

            let idx = spatial_index_sql(DatabaseEngine::Postgres, "public", "gis_live_import", "geom").unwrap();
            db_core::execute_query(&pg, &idx, 1).await.expect("create spatial index");
            let verify = db_core::execute_query(
                &pg,
                "SELECT COUNT(*) AS n, ST_GeometryType(geom) AS gt, ST_SRID(geom) AS srid, MAX(district_name) AS dn FROM public.gis_live_import GROUP BY 2,3",
                10,
            ).await.expect("verify imported table");
            assert_eq!(verify.rows.len(), 1);
            let row = &verify.rows[0];
            assert_eq!(value_i64(row.get("n")), Some(22));
            assert_eq!(value_i64(row.get("srid")), Some(4326));
            eprintln!("imported PG row summary: {:?}", row);

            let out = std::env::temp_dir().join(format!("dbstudio-f08-export-{}.gpkg", std::process::id()));
            let _ = std::fs::remove_file(&out);
            let export = build_export_request(&ExportSpec {
                profile: pg.clone(),
                schema: "public".into(),
                table: "gis_live_import".into(),
                attributes: vec!["district_name".into()],
                geometry_column: Some("geom".into()),
                output_path: out.display().to_string(),
                format_ext: ".gpkg".into(),
                out_layer: "city_export".into(),
                src_crs: "EPSG:4326".into(),
                dst_crs: "EPSG:4326".into(),
                encoding: "UTF-8".into(),
                field_map: "district_name=dn".into(),
                gdal_options: "".into(),
                extra_args: "--config OGR_SQLITE_SYNCHRONOUS OFF".into(),
            }).expect("build export request");
            gis_core::gdal_ffi::gdal_vector_translate(&export).expect("live export GPKG");
            let info = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                path: out.display().to_string(), open_options: Vec::new(), gdal_bin: None, env: BTreeMap::new(),
            }).expect("inspect exported gpkg");
            assert_eq!(info.layers.len(), 1);
            assert_eq!(info.layers[0].feature_count, Some(22));
            let out_fields: Vec<String> = info.layers[0].fields.iter().map(|f| f.name.clone()).collect();
            assert!(out_fields.iter().any(|f| f == "dn"), "out_fields={out_fields:?}");
            assert!(!out_fields.iter().any(|f| f == "district_name" || f == "CODE"), "out_fields={out_fields:?}");
            let _ = std::fs::remove_file(&out);
            let _ = db_core::execute_query(&pg, "DROP TABLE IF EXISTS public.gis_live_import", 1).await;
        });
    }

    #[test]
    fn live_mysql_import_then_export_geojson() {
        let input = r"F:\temp\city_0125.shp";
        if !std::path::Path::new(input).exists() {
            eprintln!("skip: missing {input}");
            return;
        }
        let env = load_env();
        let my = live_profile(DatabaseEngine::Mysql, &env);
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let _ = db_core::execute_query(&my, "DROP TABLE IF EXISTS gis_live_import_mysql", 1).await;
            let inspect = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                path: input.into(), open_options: vec!["ENCODING=CP936".into()], gdal_bin: None, env: BTreeMap::new(),
            }).expect("inspect shapefile");
            let layer = &inspect.layers[0];
            let fields: Vec<String> = layer.fields.iter().map(|f| f.name.clone()).collect();
            let import = build_import_request(&ImportSpec {
                profile: my.clone(),
                input_path: input.into(),
                layer_name: layer.name.clone(),
                source_fields: fields.clone(),
                source_string_fields: vec!["NAME".into(), "CODE".into()],
                target_table: "gis_live_import_mysql".into(),
                import_mode: "overwrite".into(),
                geom_col: "geom".into(),
                encoding: "CP936".into(),
                src_crs: "EPSG:4326".into(),
                dst_crs: "EPSG:4326".into(),
                field_map: "NAME=district_name, -CODE".into(),
                field_mappings: Vec::new(),
                gdal_options: "".into(),
                extra_args: "".into(),
                make_valid: false,
            }).expect("build mysql import request");
            gis_core::gdal_ffi::gdal_vector_translate(&import).expect("live import MySQL");
            let verify = db_core::execute_query(
                &my,
                "SELECT COUNT(*) AS n, MAX(district_name) AS dn FROM gis_live_import_mysql",
                10,
            ).await.expect("verify mysql import");
            assert_eq!(value_i64(verify.rows[0].get("n")), Some(22));
            eprintln!("mysql imported row summary: {:?}", verify.rows[0]);
            let out = std::env::temp_dir().join(format!("dbstudio-f08-mysql-export-{}.geojson", std::process::id()));
            let _ = std::fs::remove_file(&out);
            let export = build_export_request(&ExportSpec {
                profile: my.clone(),
                schema: "dbstudio_test".into(),
                table: "gis_live_import_mysql".into(),
                attributes: vec!["district_name".into()],
                geometry_column: Some("geom".into()),
                output_path: out.display().to_string(),
                format_ext: ".geojson".into(),
                out_layer: "mysql_export".into(),
                src_crs: "EPSG:4326".into(),
                dst_crs: "EPSG:4326".into(),
                encoding: "".into(),
                field_map: "district_name=district".into(),
                gdal_options: "".into(),
                extra_args: "".into(),
            }).expect("build mysql export request");
            gis_core::gdal_ffi::gdal_vector_translate(&export).expect("live MySQL export");
            let text = std::fs::read_to_string(&out).expect("read geojson");
            let v: serde_json::Value = serde_json::from_str(&text).expect("parse geojson");
            let feats = v.get("features").and_then(|f| f.as_array()).expect("features");
            assert_eq!(feats.len(), 22);
            assert!(feats[0].get("geometry").map(|g| !g.is_null()).unwrap_or(false));
            let props = feats[0].get("properties").and_then(|p| p.as_object()).expect("props");
            assert!(props.contains_key("district"), "props={props:?}");
            assert!(!props.contains_key("district_name") && !props.contains_key("CODE"));
            let _ = std::fs::remove_file(&out);
            let _ = db_core::execute_query(&my, "DROP TABLE IF EXISTS gis_live_import_mysql", 1).await;
        });
    }

    #[test]
    fn redis_is_rejected_by_gis_exchange() {
        let redis_profile = profile(DatabaseEngine::Redis);
        let import_err = build_import_request(&ImportSpec {
            profile: redis_profile.clone(),
            input_path: "sample.geojson".into(),
            layer_name: "sample".into(),
            source_fields: vec!["name".into()],
            source_string_fields: vec!["name".into()],
            target_table: "db0.sample".into(),
            import_mode: "create".into(),
            geom_col: "geom".into(),
            encoding: String::new(),
            src_crs: String::new(),
            dst_crs: String::new(),
            field_map: String::new(),
            field_mappings: Vec::new(),
            gdal_options: String::new(),
            extra_args: String::new(),
            make_valid: false,
        })
        .unwrap_err();
        assert!(import_err.contains("Redis"));

        let export_err = build_export_request(&ExportSpec {
            profile: redis_profile,
            schema: "db0".into(),
            table: "my_key".into(),
            attributes: vec!["value".into()],
            geometry_column: None,
            output_path: "out.geojson".into(),
            format_ext: ".geojson".into(),
            out_layer: "my_key".into(),
            src_crs: String::new(),
            dst_crs: String::new(),
            encoding: String::new(),
            field_map: String::new(),
            gdal_options: String::new(),
            extra_args: String::new(),
        })
        .unwrap_err();
        assert!(export_err.contains("Redis"));
        assert!(spatial_index_sql(DatabaseEngine::Redis, "db0", "my_key", "geom").is_none());
    }
}
