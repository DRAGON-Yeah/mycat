use crate::adapters::{DriverSession, RowsPage};
use crate::error::{AppError, AppResult};
use crate::session::SessionPool;
use serde_json::Value;
use tauri::State;

/// Table names may arrive schema-qualified (`sales.orders`) from the PG browser.
fn table_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !name.contains("..")
}

fn sql_literal(engine: &str, v: &Value) -> String {
    match v {
        Value::Null => "NULL".into(),
        Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => string_literal(engine, s),
        other => string_literal(engine, &other.to_string()),
    }
}

/// MySQL 默认开启反斜杠转义：直接写 `'C:\tmp'` 会被解释成 `\t`，
/// JSON 里的 `\n` / `\"` / 末尾反斜杠还会破坏引号配对，导致导入时
/// 语句被错误切分或 JSON 校验失败。用 utf8mb4 十六进制字面量可以
/// 完全绕过转义与 SQL_MODE 差异；空串仍保留 `''`。
///
/// PostgreSQL / SQLite 的标准字符串不做反斜杠转义，只需单引号翻倍。
fn string_literal(engine: &str, value: &str) -> String {
    if engine == "mysql" {
        if value.is_empty() {
            return "''".into();
        }
        return format!("_utf8mb4 0x{}", hex::encode(value.as_bytes()));
    }
    format!("'{}'", value.replace('\'', "''"))
}

fn quote_ident(engine: &str, name: &str) -> String {
    if engine == "mysql" {
        format!("`{}`", name.replace('`', "``"))
    } else {
        format!("\"{}\"", name.replace('"', "\"\""))
    }
}

/// `schema.table` (Postgres object browser) must be quoted part by part.
fn quote_table_name(engine: &str, table: &str) -> String {
    if engine == "mysql" {
        return quote_ident(engine, table);
    }
    match table.split_once('.') {
        Some((schema, name)) if !schema.is_empty() && !name.is_empty() => {
            format!("{}.{}", quote_ident(engine, schema), quote_ident(engine, name))
        }
        _ => quote_ident(engine, table),
    }
}

fn dump_inserts(engine: &str, table: &str, page: &RowsPage) -> String {
    if page.rows.is_empty() {
        return String::new();
    }
    let table_q = quote_table_name(engine, table);
    let cols = page
        .columns
        .iter()
        .map(|c| quote_ident(engine, &c.name))
        .collect::<Vec<_>>()
        .join(", ");
    let mut out = String::new();
    const BATCH: usize = 100;
    for chunk in page.rows.chunks(BATCH) {
        let values_list = chunk
            .iter()
            .map(|row| {
                let values = row
                    .iter()
                    .map(|value| sql_literal(engine, value))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("({values})")
            })
            .collect::<Vec<_>>()
            .join(",\n  ");
        out.push_str(&format!(
            "INSERT INTO {table_q} ({cols}) VALUES\n  {values_list};\n"
        ));
    }
    out
}

fn dump_structure(
    session: &dyn DriverSession,
    _engine_hint: &str,
    database: Option<&str>,
    table: &str,
) -> AppResult<String> {
    let ddl = session.table_ddl(database, table)?;
    Ok(format!("{}\n", ddl.trim_end()))
}

fn export_all_pages(
    session: &dyn DriverSession,
    database: Option<&str>,
    table: &str,
) -> AppResult<RowsPage> {
    let page_size = 500i64;
    let mut page = 1i64;
    let mut columns = Vec::new();
    let mut rows = Vec::new();
    let mut total = 0i64;
    loop {
        let chunk = session.query_page(database, table, page, page_size, None, None, None, None)?;
        if page == 1 {
            columns = chunk.columns.clone();
            total = chunk.total;
        }
        let empty = chunk.rows.is_empty();
        rows.extend(chunk.rows);
        if rows.len() as i64 >= total || empty {
            break;
        }
        page += 1;
    }
    Ok(RowsPage {
        columns,
        rows,
        total,
        page: 1,
        page_size: total.max(1),
    })
}

#[tauri::command(async)]
pub fn dump_table_sql(
    pool: State<'_, SessionPool>,
    connection_id: String,
    table: String,
    include_data: bool,
    engine: String,
    database: Option<String>,
) -> Result<String, String> {
    if !table_name_ok(&table) {
        return Err(AppError::Validation("非法表名".into()).to_string());
    }
    pool.with_session(&connection_id, |session| {
        let mut out = String::new();
        out.push_str(&format!("-- Dump of {table}\n"));
        out.push_str(&dump_structure(
            session,
            &engine,
            database.as_deref(),
            &table,
        )?);
        if include_data {
            if engine == "mysql" {
                out.push_str("SET FOREIGN_KEY_CHECKS=0;\n");
            }
            let data = export_all_pages(session, database.as_deref(), &table)?;
            out.push_str(&dump_inserts(&engine, &table, &data));
            if engine == "mysql" {
                out.push_str("SET FOREIGN_KEY_CHECKS=1;\n");
            }
        }
        Ok(out)
    })
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::{sqlite::SqliteSession, ConnectOpts};
    use std::fs;

    #[test]
    fn dump_sqlite_includes_create_and_insert() {
        let path = std::env::temp_dir().join(format!("dump-{}.db", uuid::Uuid::new_v4()));
        let _ = fs::remove_file(&path);
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE demo(id INTEGER PRIMARY KEY, name TEXT);
                 INSERT INTO demo(name) VALUES ('x');",
            )
            .unwrap();
        }
        let session = SqliteSession::connect(&ConnectOpts {
            engine: "sqlite".into(),
            host: Some(path.display().to_string()),
            port: None,
            database: None,
            user: None,
            password: None,
            ssl_mode: None,
            ssl_trust: None,
            ssh_enabled: None,
            ssh_host: None,
            ssh_port: None,
            ssh_user: None,
            ssh_password: None,
        })
        .unwrap();
        let mut sql = String::new();
        sql.push_str(&dump_structure(&session, "sqlite", None, "demo").unwrap());
        let data = export_all_pages(&session, None, "demo").unwrap();
        sql.push_str(&dump_inserts("sqlite", "demo", &data));
        assert!(sql.contains("CREATE TABLE"));
        assert!(sql.contains("INSERT INTO"));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn mysql_strings_use_hex_literal() {
        let value = Value::String("Macintosh; \\'quote\nline".into());
        let literal = sql_literal("mysql", &value);
        assert!(literal.starts_with("_utf8mb4 0x"));
        assert!(!literal.contains(';'));
        assert!(!literal.contains('\n'));
        assert!(!literal.contains('\''));
        assert!(literal.contains(&hex::encode("Macintosh")));
        assert_eq!(sql_literal("mysql", &Value::String(String::new())), "''");
    }

    #[test]
    fn other_engines_quote_strings() {
        assert_eq!(
            sql_literal("postgres", &Value::String("a'b\\c".into())),
            "'a''b\\c'"
        );
        assert_eq!(
            sql_literal("sqlite", &Value::String("a'b".into())),
            "'a''b'"
        );
    }

    fn mysql_live_opts() -> Option<ConnectOpts> {
        if std::env::var("MYCAT_MYSQL_TEST").ok().as_deref() != Some("1") {
            return None;
        }
        Some(ConnectOpts {
            engine: "mysql".into(),
            host: Some(std::env::var("MYCAT_MYSQL_HOST").unwrap_or_else(|_| "127.0.0.1".into())),
            port: Some(
                std::env::var("MYCAT_MYSQL_PORT")
                    .ok()
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(3307),
            ),
            database: Some("demo".into()),
            user: Some(std::env::var("MYCAT_MYSQL_USER").unwrap_or_else(|_| "navicat".into())),
            password: Some(
                std::env::var("MYCAT_MYSQL_PASSWORD").unwrap_or_else(|_| "navicat".into()),
            ),
            ssl_mode: Some("disable".into()),
            ssl_trust: None,
            ssh_enabled: None,
            ssh_host: None,
            ssh_port: None,
            ssh_user: None,
            ssh_password: None,
        })
    }

    /// MySQL dump/import roundtrip: JSON escapes, backslash + quote, semicolon.
    #[test]
    fn mysql_dump_roundtrip_preserves_tricky_strings() {
        use crate::adapters::mysql_adapter::MysqlSession;

        let Some(opts) = mysql_live_opts() else {
            return;
        };
        let session = MysqlSession::connect(&opts).expect("mysql connect");
        let table = format!("mycat_dump_{}", uuid::Uuid::new_v4().simple());
        let json_text = r#"{"a":"b\n","path":"C:\\tmp"}"#;
        let text_value = r#"Mozilla/5.0 (Macintosh; Intel Mac OS X) \'quote"#;

        session
            .execute_sql(&format!(
                "DROP TABLE IF EXISTS `{table}`"
            ))
            .expect("drop old");
        session
            .execute_sql(&format!(
                "CREATE TABLE `{table}` (id INT PRIMARY KEY, j JSON, s TEXT)"
            ))
            .expect("create");
        session
            .execute_sql(&format!(
                "INSERT INTO `{table}` (id, j, s) VALUES (1, _utf8mb4 0x{}, _utf8mb4 0x{})",
                hex::encode(json_text),
                hex::encode(text_value)
            ))
            .expect("insert fixture");

        let structure = dump_structure(&session, "mysql", Some("demo"), &table).expect("ddl");
        let data = export_all_pages(&session, Some("demo"), &table).expect("data");
        let inserts = dump_inserts("mysql", &table, &data);
        assert!(inserts.contains("_utf8mb4 0x"));
        assert!(!inserts.contains(text_value));

        session
            .execute_sql(&format!("DROP TABLE `{table}`"))
            .expect("drop source");
        session.execute_sql(&structure).expect("recreate");
        session.execute_sql(&inserts).expect("re-import dump");

        let rows = session
            .execute_sql(&format!(
                "SELECT s, JSON_UNQUOTE(JSON_EXTRACT(j, '$.path')) FROM `{table}`"
            ))
            .expect("verify");
        assert_eq!(rows.rows.len(), 1);
        assert_eq!(rows.rows[0][0], Value::String(text_value.into()));
        assert_eq!(rows.rows[0][1], Value::String(r"C:\tmp".into()));

        session
            .execute_sql(&format!("DROP TABLE `{table}`"))
            .expect("cleanup");
    }
}
