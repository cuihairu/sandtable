//! DuckDB query command domain (desktop shell): read-only SQL whitelist +
//! input view registration + cell-to-text conversion. SQL only reads
//! results and never enters the simulation path.

use std::path::{Path, PathBuf};

/// Local analysis layer (doc ch. 09 red line: DuckDB only reads results,
/// never enters the simulation path): input files are registered as views
/// by stem (summary.csv → summary; parquet uses read_parquet), SQL runs and
/// returns `{columns, rows}`; same source as the CLI `query` subcommand
/// (view names gated by is_ident against injection, columns from DESCRIBE,
/// cells converted to display text). SQL allows only read-only SELECT/WITH
/// (file table functions and write statements are forbidden). Input paths
/// are canonicalized to an existing regular file (rejecting directories,
/// missing paths, and symlink escapes); this command reads **user-selected
/// result files** (dialog / typed path / download directory, design in
/// doc 18 Phase 7 steps 5-6), not files under a single "application data
/// directory", so there is no single-directory restriction — the read-only
/// boundary is enforced by the SQL word whitelist.
#[tauri::command]
pub(crate) fn query(inputs: Vec<String>, sql: String) -> Result<serde_json::Value, String> {
    use duckdb::types::ValueRef;
    use duckdb::Connection;

    let sql = validate_query_sql(&sql)?;
    let conn = Connection::open_in_memory().map_err(|e| format!("打开 DuckDB 内存库失败: {e}"))?;
    for path in &inputs {
        let p = resolve_query_input(path)?;
        let stem = path
            .rsplit(['/', '\\'])
            .next()
            .and_then(|s| s.rsplit_once('.'))
            .map(|(stem, _)| stem)
            .ok_or_else(|| format!("无法从 {path} 取视图名"))?;
        if !is_ident(stem) {
            return Err(format!(
                "视图名 {stem:?} 非法:文件名词根须为 [A-Za-z_][A-Za-z0-9_]*"
            ));
        }
        let p = p.to_string_lossy().replace('\'', "''");
        let ddl = if p.ends_with(".parquet") {
            format!("CREATE VIEW {stem} AS SELECT * FROM read_parquet('{p}')")
        } else {
            format!("CREATE VIEW {stem} AS SELECT * FROM read_csv_auto('{p}', header = true)")
        };
        conn.execute_batch(&ddl)
            .map_err(|e| format!("注册视图 {stem} 失败: {e}"))?;
    }

    // Column names come from DESCRIBE (planning-time metadata, the query
    // body is not executed): the prepare-stage C API does not expose result
    // columns, column_names only becomes available after execution.
    let mut desc = conn
        .prepare(&format!("DESCRIBE {sql}"))
        .map_err(|e| format!("查询准备失败: {e}"))?;
    let mut dcur = desc.query([]).map_err(|e| format!("查询准备失败: {e}"))?;
    let mut names = Vec::new();
    while let Some(r) = dcur.next().map_err(|e| format!("查询准备失败: {e}"))? {
        let n: String = r.get(0).map_err(|e| format!("列名读取失败: {e}"))?;
        names.push(n);
    }

    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| format!("查询准备失败: {e}"))?;
    let ncols = names.len();
    let mut rows = Vec::new();
    let mut cur = stmt.query([]).map_err(|e| format!("查询执行失败: {e}"))?;
    while let Some(r) = cur.next().map_err(|e| format!("查询执行失败: {e}"))? {
        let mut row = Vec::with_capacity(ncols);
        for i in 0..ncols {
            let s = match r.get_ref(i).map_err(|e| format!("单元格读取失败: {e}"))? {
                ValueRef::Null => String::new(),
                ValueRef::Boolean(v) => v.to_string(),
                ValueRef::TinyInt(v) => v.to_string(),
                ValueRef::SmallInt(v) => v.to_string(),
                ValueRef::Int(v) => v.to_string(),
                ValueRef::BigInt(v) => v.to_string(),
                ValueRef::HugeInt(v) => v.to_string(),
                ValueRef::UTinyInt(v) => v.to_string(),
                ValueRef::USmallInt(v) => v.to_string(),
                ValueRef::UInt(v) => v.to_string(),
                ValueRef::UBigInt(v) => v.to_string(),
                ValueRef::Float(v) => v.to_string(),
                ValueRef::Double(v) => v.to_string(),
                ValueRef::Decimal(v) => v.to_string(),
                ValueRef::Text(v) => String::from_utf8_lossy(v).into_owned(),
                ValueRef::Blob(v) => String::from_utf8_lossy(v).into_owned(),
                other => format!("{other:?}"),
            };
            row.push(s);
        }
        rows.push(row);
    }
    Ok(serde_json::json!({ "columns": names, "rows": rows }))
}

/// SQL whitelist (I-010): only read-only SELECT / WITH queries are allowed.
/// DuckDB file table functions (read_csv_auto / read_parquet etc.) and write
/// statements (COPY / INSERT / CREATE etc.) are all rejected, preventing the
/// WebView from reading arbitrary local files or writing to disk via query.
pub(crate) fn validate_query_sql(raw: &str) -> Result<&str, String> {
    let sql = raw.trim().trim_end_matches(';').trim();
    if sql.is_empty() {
        return Err("查询 SQL 不可为空".into());
    }
    let upper = sql.to_ascii_uppercase();
    if !(upper.starts_with("SELECT ") || upper.starts_with("WITH ")) {
        return Err("查询仅允许只读 SELECT/WITH 语句".into());
    }
    // File table functions and write statements: even when a statement
    // starts with SELECT, it can still reference file table functions
    // (read_csv_auto / read_parquet reading arbitrary local paths) or write
    // to disk through a clause — block all of them.
    // 2026-11-05 audit finding: the word list originally lacked
    // read_text/read_blob (scalar file reads) and read_ndjson/
    // read_json_objects/parquet_scan/glob (file table functions), so
    // `SELECT * FROM read_text('/etc/passwd')` could bypass the SELECT
    // prefix check and read arbitrary files; all DuckDB file access / write
    // entry points are now included (glob path enumeration, INSTALL/LOAD,
    // etc.).
    for word in [
        "READ_CSV_AUTO",
        "READ_CSV",
        "READ_PARQUET",
        "READ_JSON",
        "READ_JSON_AUTO",
        "READ_JSON_OBJECTS_AUTO",
        "READ_JSON_OBJECTS",
        "READ_NDJSON_AUTO",
        "READ_NDJSON",
        "READ_XLSX",
        "READ_TEXT",
        "READ_BLOB",
        "PARQUET_SCAN",
        "GLOB",
        "COPY",
        "INSERT",
        "UPDATE",
        "DELETE",
        "CREATE",
        "DROP",
        "CREATE_VIEW",
        "CREATE_TABLE",
        "ATTACH",
        "DETACH",
        "PRAGMA",
        "EXPORT",
        "INSTALL",
        "LOAD",
        "CALL",
        "IMPORT",
    ] {
        if contains_word(&upper, word) {
            return Err(format!(
                "查询包含被禁用的 {word},只读查询不允许文件访问或写操作"
            ));
        }
    }
    Ok(sql)
}

/// Word-boundary check (ASCII): `SELECT` and `SELECTED` are not confused.
pub(crate) fn contains_word(haystack: &str, word: &str) -> bool {
    let bytes = haystack.as_bytes();
    let w = word.as_bytes();
    if w.is_empty() || bytes.len() < w.len() {
        return false;
    }
    (0..=bytes.len() - w.len()).any(|i| {
        if &bytes[i..i + w.len()] != w {
            return false;
        }
        let before_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_';
        let after = i + w.len();
        let after_ok =
            after == bytes.len() || !bytes[after].is_ascii_alphanumeric() && bytes[after] != b'_';
        before_ok && after_ok
    })
}

/// Verify an input path exists and is a regular file (I-010):
/// canonicalize resolves `..` and symlinks; directories and non-regular
/// files are rejected.
pub(crate) fn resolve_query_input(raw: &str) -> Result<PathBuf, String> {
    if raw.trim().is_empty() {
        return Err("输入路径不可为空".into());
    }
    let path = Path::new(raw);
    let resolved = path
        .canonicalize()
        .map_err(|_| format!("输入路径不可访问: {raw}"))?;
    let meta = std::fs::metadata(&resolved).map_err(|_| format!("输入路径不可访问: {raw}"))?;
    if !meta.is_file() {
        return Err(format!("输入路径不是普通文件: {raw}"));
    }
    Ok(resolved)
}

/// A view name must be a valid identifier (it is spliced into DDL, so
/// injection is blocked at registration).
pub(crate) fn is_ident(s: &str) -> bool {
    let mut cs = s.chars();
    matches!(cs.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && cs.all(|c| c.is_ascii_alphanumeric() || c == '_')
}
