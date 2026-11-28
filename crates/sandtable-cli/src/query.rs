//! DuckDB query surface (doc ch. 09 hard line: read-only result queries,
//! never on the simulation path). SQL read-only whitelist + inputs
//! registered as views by file stem + terminal table output.

#[cfg(feature = "duckdb")]
use std::path::PathBuf;

#[cfg(feature = "duckdb")]
use anyhow::Context;

/// SQL query result: (column names, rows).
#[cfg(feature = "duckdb")]
type QueryResult = (Vec<String>, Vec<Vec<String>>);

/// SQL whitelist (same terms as I-010, landed first in the desktop tauri
/// layer 2026-11-05, completed on the CLI side = ST-AUD-10 loose-end
/// closeout): only read-only SELECT / WITH queries are allowed. DuckDB's
/// file table functions (read_csv_auto / read_parquet etc.) and write
/// statements (COPY / INSERT / CREATE etc.) are always refused — file
/// access goes only through the `--input` view registration path; SQL may
/// not bring its own.
// With the duckdb feature off, the only consumer run_query is out of the
// compile surface and only unit tests reference it → allow dead code
#[cfg_attr(not(feature = "duckdb"), allow(dead_code))]
fn validate_query_sql(raw: &str) -> Result<&str, String> {
    let sql = raw.trim().trim_end_matches(';').trim();
    if sql.is_empty() {
        return Err("查询 SQL 不可为空".into());
    }
    let upper = sql.to_ascii_uppercase();
    if !(upper.starts_with("SELECT ") || upper.starts_with("WITH ")) {
        return Err("查询仅允许只读 SELECT/WITH 语句".into());
    }
    // File table functions and write statements: even if the statement
    // starts with SELECT, it can still reference file table functions
    // internally (read_csv_auto / read_parquet read arbitrary local paths)
    // or write to disk via clauses — all intercepted.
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

/// Word-boundary check (ASCII): `SELECT` and `SELECTED` are not conflated.
#[cfg_attr(not(feature = "duckdb"), allow(dead_code))]
fn contains_word(haystack: &str, word: &str) -> bool {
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

/// Run SQL over result datasets on disk (doc ch. 09 hard line: DuckDB
/// reads results read-only, never on the simulation path). Inputs are
/// registered as views by file stem: summary.csv → summary.
#[cfg(feature = "duckdb")]
pub(crate) fn run_query(inputs: &[PathBuf], sql: &str) -> anyhow::Result<QueryResult> {
    use duckdb::Connection;

    // Same terms as I-010: pass the read-only whitelist before touching
    // DuckDB
    let sql = validate_query_sql(sql).map_err(anyhow::Error::msg)?;

    let conn = Connection::open_in_memory().context("打开 DuckDB 内存库失败")?;
    for path in inputs {
        // canonicalize the input path to eliminate `..` and symlinks; only
        // existing regular files are accepted
        let resolved = path
            .canonicalize()
            .with_context(|| format!("输入路径不可访问: {}", path.display()))?;
        if !resolved.is_file() {
            anyhow::bail!("输入路径不是普通文件: {}", path.display());
        }
        let stem = resolved
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or_else(|| anyhow::anyhow!("无法从 {} 取视图名", path.display()))?;
        if !is_ident(stem) {
            anyhow::bail!("视图名 {stem:?} 非法:文件名词根须为 [A-Za-z_][A-Za-z0-9_]*");
        }
        // Path goes into a DDL literal: single quotes doubled (view names
        // already intercepted by is_ident)
        let p = resolved.to_string_lossy().replace('\'', "''");
        let ddl = match resolved.extension().and_then(|e| e.to_str()) {
            Some("parquet") => format!("CREATE VIEW {stem} AS SELECT * FROM read_parquet('{p}')"),
            _ => format!("CREATE VIEW {stem} AS SELECT * FROM read_csv_auto('{p}', header = true)"),
        };
        conn.execute_batch(&ddl)
            .with_context(|| format!("注册视图 {stem} 失败({})", path.display()))?;
    }

    // Column names come from DESCRIBE (plan-time metadata, query body not
    // executed): the prepare-stage C API does not expose result columns;
    // column_names only becomes available after execution
    let mut desc = conn.prepare(&format!("DESCRIBE {sql}"))?;
    let mut dcur = desc.query([])?;
    let mut names = Vec::new();
    while let Some(r) = dcur.next()? {
        let n: String = r.get(0)?;
        names.push(n);
    }

    let mut stmt = conn.prepare(sql)?;
    let ncols = names.len();
    let mut rows = Vec::new();
    let mut cur = stmt.query([])?;
    while let Some(r) = cur.next()? {
        let mut row = Vec::with_capacity(ncols);
        for i in 0..ncols {
            row.push(cell_string(r, i)?);
        }
        rows.push(row);
    }
    Ok((names, rows))
}

/// View names must be valid identifiers (spliced into DDL; injection
/// intercepted at registration).
#[cfg(feature = "duckdb")]
fn is_ident(s: &str) -> bool {
    let mut cs = s.chars();
    matches!(cs.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && cs.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Cell to display text: numbers/text convert directly; composite types go
/// through Debug.
#[cfg(feature = "duckdb")]
fn cell_string(r: &duckdb::Row<'_>, i: usize) -> anyhow::Result<String> {
    use duckdb::types::ValueRef;
    let s = match r.get_ref(i)? {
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
        ValueRef::UHugeInt(v) => v.to_string(),
        ValueRef::Float(v) => v.to_string(),
        ValueRef::Double(v) => v.to_string(),
        ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned(),
        ValueRef::Date32(v) => v.to_string(),
        other => format!("{other:?}"),
    };
    Ok(s)
}

/// Simple table output: aligned by column width (human-readable terminal,
/// targeting stdout).
#[cfg(feature = "duckdb")]
pub(crate) fn print_table((names, rows): &QueryResult) {
    if names.is_empty() {
        return;
    }
    let mut widths: Vec<usize> = names.iter().map(|n| n.chars().count()).collect();
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            widths[i] = widths[i].max(c.chars().count());
        }
    }
    let line = |cells: &[String]| {
        cells
            .iter()
            .enumerate()
            .map(|(i, c)| format!("{c:>width$}", width = widths[i]))
            .collect::<Vec<_>>()
            .join("  ")
    };
    println!("{}", line(names));
    let rule = widths
        .iter()
        .map(|w| "-".repeat(*w))
        .collect::<Vec<_>>()
        .join("  ");
    println!("{rule}");
    for r in rows {
        println!("{}", line(r));
    }
    println!("({} 行)", rows.len());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Same terms as I-010 · read-only whitelist: file table functions and
    /// write operations embedded in statements are caught by the word list,
    /// error messages name the banned keyword; SELECTED is not a false
    /// positive of the word boundary.
    #[test]
    fn query_rejects_file_functions_and_writes() {
        for (sql, needle) in [
            (
                "SELECT * FROM read_csv_auto('/etc/passwd')",
                "READ_CSV_AUTO",
            ),
            (
                "SELECT * FROM read_parquet('/data/x.parquet')",
                "READ_PARQUET",
            ),
            ("SELECT * FROM read_text('/etc/passwd')", "READ_TEXT"),
            ("SELECT * FROM read_blob('/etc/passwd')", "READ_BLOB"),
            ("SELECT * FROM read_ndjson('/data/x.json')", "READ_NDJSON"),
            (
                "SELECT * FROM read_ndjson_auto('/data/x.json')",
                "READ_NDJSON_AUTO",
            ),
            (
                "SELECT * FROM read_json_objects('/data/x.json')",
                "READ_JSON_OBJECTS",
            ),
            (
                "SELECT * FROM read_json_objects_auto('/data/x.json')",
                "READ_JSON_OBJECTS_AUTO",
            ),
            (
                "SELECT * FROM parquet_scan('/data/x.parquet')",
                "PARQUET_SCAN",
            ),
            ("SELECT * FROM glob('/tmp/*')", "GLOB"),
            ("SELECT * FROM t; DELETE FROM t", "DELETE"),
        ] {
            let err = validate_query_sql(sql).unwrap_err();
            assert!(err.contains(needle), "{sql} -> {err}");
        }
        // Non-SELECT/WITH prefixes (COPY/INSERT/CREATE etc.): refused
        // directly by the upfront read-only gate
        for sql in [
            "COPY (SELECT * FROM t) TO '/tmp/x.csv'",
            "INSERT INTO t VALUES (1)",
            "CREATE TABLE t AS SELECT 1",
        ] {
            let err = validate_query_sql(sql).unwrap_err();
            assert!(err.contains("仅允许只读"), "{sql} -> {err}");
        }
        assert!(validate_query_sql("SELECT * FROM t").is_ok());
        assert!(validate_query_sql("WITH x AS (SELECT 1) SELECT * FROM x").is_ok());
        assert!(validate_query_sql("SELECTED").is_err());
        assert!(validate_query_sql("").is_err());
    }
}
