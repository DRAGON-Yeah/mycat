use crate::adapters::ConnectOpts;
use crate::error::{AppError, AppResult};
use mongodb::bson::{doc, Bson, Document};
use mongodb::options::{ClientOptions, Credential};
use mongodb::sync::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

const DEFAULT_PORT: i64 = 27017;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_PAGE_SIZE: i64 = 500;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MongoDocPage {
    /// 每篇文档都是 relaxed Extended JSON 对象
    pub documents: Vec<Value>,
    pub total: i64,
    pub page: i64,
    pub page_size: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MongoCommandResult {
    pub value: Value,
    pub elapsed_ms: u128,
}

/// MongoDB 独立会话。文档模型，不复用 SQL 的表/列抽象。
pub struct MongoSession {
    client: Client,
}

impl MongoSession {
    pub fn connect(opts: &ConnectOpts) -> AppResult<Self> {
        let uri = build_mongo_uri(opts)?;
        let mut options = ClientOptions::parse(uri.as_str())
            .run()
            .map_err(map_mongo_err)?;
        options.app_name = Some("Mycat".into());
        options.connect_timeout = Some(CONNECT_TIMEOUT);
        options.server_selection_timeout = Some(CONNECT_TIMEOUT);
        // 认证信息通过 Credential 显式传入：默认数据库（URI path）与认证库解耦。
        // root / Atlas / 容器初始化账号都在 admin，写进 URI query 容易被路径或
        // 解析顺序影响，导致 SCRAM AuthenticationFailed (code 18)。
        options.credential = build_credential(opts);
        let client = Client::with_options(options).map_err(map_mongo_err)?;
        let session = Self { client };
        session.ping()?;
        Ok(session)
    }

    pub fn ping(&self) -> AppResult<()> {
        self.client
            .database("admin")
            .run_command(doc! { "ping": 1 })
            .run()
            .map(|_| ())
            .map_err(map_mongo_err)
    }

    pub fn list_databases(&self) -> AppResult<Vec<String>> {
        let mut names = self
            .client
            .list_database_names()
            .run()
            .map_err(map_mongo_err)?;
        names.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()));
        Ok(names)
    }

    pub fn list_collections(&self, database: &str) -> AppResult<Vec<String>> {
        let database = require_name(database, "数据库")?;
        let mut names = self
            .client
            .database(database)
            .list_collection_names()
            .run()
            .map_err(map_mongo_err)?;
        names.sort();
        Ok(names)
    }

    pub fn find_page(
        &self,
        database: &str,
        collection: &str,
        filter: &str,
        sort: Option<&str>,
        page: i64,
        page_size: i64,
    ) -> AppResult<MongoDocPage> {
        let database = require_name(database, "数据库")?;
        let collection = require_name(collection, "集合")?;
        let page = page.max(1);
        let page_size = page_size.clamp(1, MAX_PAGE_SIZE);
        let filter = parse_document(filter, "筛选条件")?;
        let sort = match sort.map(str::trim).filter(|s| !s.is_empty()) {
            Some(text) => Some(parse_document(text, "排序")?),
            None => None,
        };

        let coll = self
            .client
            .database(database)
            .collection::<Document>(collection);
        let total = coll
            .count_documents(filter.clone())
            .run()
            .map_err(map_mongo_err)? as i64;

        let mut find = coll
            .find(filter)
            .skip(((page - 1).max(0) as u64) * page_size as u64)
            .limit(page_size);
        if let Some(sort) = sort {
            find = find.sort(sort);
        }
        let cursor = find.run().map_err(map_mongo_err)?;

        let mut documents = Vec::new();
        for item in cursor {
            let document = item.map_err(map_mongo_err)?;
            documents.push(document_to_json(document));
        }

        Ok(MongoDocPage {
            documents,
            total,
            page,
            page_size,
        })
    }

    /// 插入一篇文档，返回 `_id` 的 relaxed Extended JSON。
    pub fn insert_document(
        &self,
        database: &str,
        collection: &str,
        document: &str,
    ) -> AppResult<Value> {
        let database = require_name(database, "数据库")?;
        let collection = require_name(collection, "集合")?;
        let document = parse_document(document, "文档")?;
        if document.is_empty() {
            return Err(AppError::Validation("文档不能为空".into()));
        }
        let result = self
            .client
            .database(database)
            .collection::<Document>(collection)
            .insert_one(document)
            .run()
            .map_err(map_mongo_err)?;
        Ok(result.inserted_id.into_relaxed_extjson())
    }

    /// 按 `_id` 整篇替换文档，返回受影响行数。
    pub fn replace_document(
        &self,
        database: &str,
        collection: &str,
        id_json: &str,
        document: &str,
    ) -> AppResult<i64> {
        let database = require_name(database, "数据库")?;
        let collection = require_name(collection, "集合")?;
        let filter = id_filter(id_json)?;
        let mut replacement = parse_document(document, "文档")?;
        // 替换文档的 _id 必须与查询一致；未填写时沿用原 _id。
        let id = filter
            .get("_id")
            .cloned()
            .ok_or_else(|| AppError::Validation("缺少 _id".into()))?;
        match replacement.get("_id") {
            Some(existing) if existing != &id => {
                return Err(AppError::Validation("文档的 _id 不可修改".into()));
            }
            Some(_) => {}
            None => {
                replacement.insert("_id", id);
            }
        }
        let result = self
            .client
            .database(database)
            .collection::<Document>(collection)
            .replace_one(filter, replacement)
            .run()
            .map_err(map_mongo_err)?;
        Ok(result.modified_count as i64)
    }

    pub fn delete_document(
        &self,
        database: &str,
        collection: &str,
        id_json: &str,
    ) -> AppResult<i64> {
        let database = require_name(database, "数据库")?;
        let collection = require_name(collection, "集合")?;
        let filter = id_filter(id_json)?;
        let result = self
            .client
            .database(database)
            .collection::<Document>(collection)
            .delete_one(filter)
            .run()
            .map_err(map_mongo_err)?;
        Ok(result.deleted_count as i64)
    }

    /// 执行 MongoDB 命令（JSON 文档语法），或 `show dbs` / `show collections`。
    pub fn run_command(&self, database: &str, command: &str) -> AppResult<MongoCommandResult> {
        let database = require_name(database, "数据库")?;
        let started = std::time::Instant::now();
        let text = command.trim();
        if text.is_empty() {
            return Err(AppError::Validation("命令不能为空".into()));
        }

        match meta_command(text) {
            Some(MetaCommand::ListDatabases) => {
                let databases = self.list_databases()?;
                return Ok(MongoCommandResult {
                    value: json!({ "ok": 1, "databases": databases }),
                    elapsed_ms: started.elapsed().as_millis(),
                });
            }
            Some(MetaCommand::ListCollections) => {
                let collections = self.list_collections(database)?;
                return Ok(MongoCommandResult {
                    value: json!({ "ok": 1, "collections": collections }),
                    elapsed_ms: started.elapsed().as_millis(),
                });
            }
            None => {}
        }

        let document = parse_document(text, "命令")?;
        if document.is_empty() {
            return Err(AppError::Validation("命令不能为空".into()));
        }
        let result = self
            .client
            .database(database)
            .run_command(document)
            .run()
            .map_err(map_mongo_err)?;
        Ok(MongoCommandResult {
            value: document_to_json(result),
            elapsed_ms: started.elapsed().as_millis(),
        })
    }
}

/// 命令面板的导航类命令（不发送到服务器）。
#[derive(Debug, PartialEq)]
enum MetaCommand {
    ListDatabases,
    ListCollections,
}

fn meta_command(text: &str) -> Option<MetaCommand> {
    let normalized = text.trim().trim_end_matches(';').trim().to_lowercase();
    match normalized.as_str() {
        "show dbs" | "show databases" => Some(MetaCommand::ListDatabases),
        "show collections" | "show tables" => Some(MetaCommand::ListCollections),
        _ => None,
    }
}

fn require_name<'a>(value: &'a str, label: &str) -> AppResult<&'a str> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation(format!("{label}不能为空")));
    }
    Ok(trimmed)
}

/// 解析 plain JSON / MongoDB Extended JSON 文档。
pub fn parse_document(text: &str, label: &str) -> AppResult<Document> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(Document::new());
    }
    let value: Value = serde_json::from_str(trimmed)
        .map_err(|err| AppError::Validation(format!("{label}不是合法 JSON: {err}")))?;
    let bson = Bson::try_from(value)
        .map_err(|err| AppError::Validation(format!("{label}无法转换为 BSON: {err}")))?;
    match bson {
        Bson::Document(document) => Ok(document),
        _ => Err(AppError::Validation(format!("{label}必须是 JSON 对象"))),
    }
}

fn id_filter(id_json: &str) -> AppResult<Document> {
    let trimmed = id_json.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation("缺少 _id".into()));
    }
    let value: Value = serde_json::from_str(trimmed)
        .map_err(|err| AppError::Validation(format!("_id 不是合法 JSON: {err}")))?;
    let bson = Bson::try_from(value)
        .map_err(|err| AppError::Validation(format!("_id 无法转换为 BSON: {err}")))?;
    Ok(doc! { "_id": bson })
}

fn document_to_json(document: Document) -> Value {
    // MongoDB 的 BSON 类型（ObjectId / Date / Decimal128 等）在 relaxed EJSON
    // 里是可读形式，前端直接按 JSON 展示即可。
    Bson::Document(document).into_relaxed_extjson()
}

fn map_mongo_err(err: mongodb::error::Error) -> AppError {
    AppError::Driver(format!("MongoDB: {err}"))
}

fn build_mongo_uri(opts: &ConnectOpts) -> AppResult<String> {
    let host = opts
        .host
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::Validation("主机不能为空".into()))?;
    if host.contains("://") {
        return Err(AppError::Validation(
            "主机只填写地址，例如 127.0.0.1（不要包含 mongodb://）".into(),
        ));
    }
    let port = opts.port.unwrap_or(DEFAULT_PORT);
    if !(1..=65535).contains(&port) {
        return Err(AppError::Validation("端口非法，应在 1–65535".into()));
    }

    let database = opts
        .database
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(database) = database {
        if database.contains('/') || database.contains('?') || database.contains('#') {
            return Err(AppError::Validation(
                "数据库名不能包含 / ? # 等字符".into(),
            ));
        }
    }

    let mut params: Vec<String> = vec!["directConnection=true".into()];
    let ssl = opts
        .ssl_mode
        .as_deref()
        .map(|mode| mode.eq_ignore_ascii_case("require"))
        .unwrap_or(false);
    if ssl {
        params.push("tls=true".into());
        if opts.ssl_trust.unwrap_or(false) {
            params.push("tlsAllowInvalidCertificates=true".into());
        }
    }

    let path = database
        .map(|db| format!("/{}", encode_component(db)))
        .unwrap_or_default();
    Ok(format!(
        "mongodb://{host}:{port}{path}?{}",
        params.join("&")
    ))
}

/// 认证信息不写进 URI：显式指定认证库为 admin，避免默认数据库改变 authSource。
fn build_credential(opts: &ConnectOpts) -> Option<Credential> {
    let username = opts
        .user
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let password = opts.password.clone().unwrap_or_default();
    Some(
        Credential::builder()
            .username(username.to_string())
            .password(password)
            .source("admin".to_string())
            .build(),
    )
}

fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_opts() -> ConnectOpts {
        ConnectOpts {
            engine: "mongodb".into(),
            host: Some("127.0.0.1".into()),
            port: Some(27017),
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
        }
    }

    fn live_opts() -> Option<ConnectOpts> {
        if std::env::var("MYCAT_MONGO_TEST").ok().as_deref() != Some("1") {
            return None;
        }
        let user = std::env::var("MYCAT_MONGO_USER").ok();
        let default_db = std::env::var("MYCAT_MONGO_DB").unwrap_or_else(|_| "mycat_test".into());
        Some(ConnectOpts {
            engine: "mongodb".into(),
            host: Some(std::env::var("MYCAT_MONGO_HOST").unwrap_or_else(|_| "127.0.0.1".into())),
            port: Some(
                std::env::var("MYCAT_MONGO_PORT")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(27017),
            ),
            // 默认数据库写进 URI path；认证库由 Credential 固定为 admin。
            database: Some(default_db),
            user,
            password: std::env::var("MYCAT_MONGO_PASSWORD").ok(),
            ssl_mode: Some("disable".into()),
            ssl_trust: Some(false),
            ssh_enabled: Some(false),
            ssh_host: None,
            ssh_port: None,
            ssh_user: None,
            ssh_password: None,
        })
    }

    #[test]
    fn mongo_uri_plain() {
        assert_eq!(
            build_mongo_uri(&base_opts()).unwrap(),
            "mongodb://127.0.0.1:27017?directConnection=true"
        );
    }

    #[test]
    fn mongo_uri_database_and_credential() {
        let mut opts = base_opts();
        opts.database = Some("app".into());
        opts.user = Some("demo".into());
        let password = "pass with space";
        opts.password = Some(password.into());

        // 认证信息不再出现在 URI 中（避免 URL 编码/解析影响 SCRAM）。
        let uri = build_mongo_uri(&opts).unwrap();
        assert_eq!(
            uri,
            "mongodb://127.0.0.1:27017/app?directConnection=true"
        );

        let credential = build_credential(&opts).expect("credential");
        assert_eq!(credential.username.as_deref(), Some("demo"));
        assert_eq!(credential.password.as_deref(), Some(password));
        assert_eq!(credential.source.as_deref(), Some("admin"));
    }

    #[test]
    fn mongo_credential_source_is_always_admin() {
        let mut opts = base_opts();
        opts.user = Some("demo".into());
        opts.password = Some("pw".into());
        assert_eq!(
            build_credential(&opts).unwrap().source.as_deref(),
            Some("admin")
        );

        // 默认数据库不应改变认证库。
        opts.database = Some("app".into());
        assert_eq!(
            build_credential(&opts).unwrap().source.as_deref(),
            Some("admin")
        );

        // 无用户名时不设置 Credential。
        assert!(build_credential(&base_opts()).is_none());
    }

    #[test]
    fn mongo_uri_tls_insecure() {
        let mut opts = base_opts();
        opts.ssl_mode = Some("require".into());
        opts.ssl_trust = Some(true);
        let uri = build_mongo_uri(&opts).unwrap();
        assert!(uri.contains("tls=true"));
        assert!(uri.contains("tlsAllowInvalidCertificates=true"));
    }

    #[test]
    fn mongo_uri_rejects_scheme_in_host() {
        let mut opts = base_opts();
        opts.host = Some("mongodb://127.0.0.1".into());
        assert!(build_mongo_uri(&opts).is_err());
    }

    #[test]
    fn mongo_parse_document_supports_extended_json() {
        let filter = parse_document(
            r#"{"_id":{"$oid":"65f0c2a1b4d3e4f5a6b7c8d9"},"age":{"$gt":18}}"#,
            "筛选条件",
        )
        .unwrap();
        assert!(matches!(filter.get("_id"), Some(Bson::ObjectId(_))));
    }

    #[test]
    fn mongo_parse_document_rejects_array() {
        assert!(parse_document("[1,2]", "文档").is_err());
        assert!(parse_document("{oops", "文档").is_err());
        assert!(parse_document("   ", "文档").unwrap().is_empty());
    }

    #[test]
    fn mongo_meta_commands() {
        assert_eq!(meta_command("show dbs"), Some(MetaCommand::ListDatabases));
        assert_eq!(meta_command("SHOW DATABASES;"), Some(MetaCommand::ListDatabases));
        assert_eq!(
            meta_command("show collections"),
            Some(MetaCommand::ListCollections)
        );
        assert_eq!(meta_command(r#"{"ping":1}"#), None);
    }

    #[test]
    fn mongo_id_filter_string_and_oid() {
        let string_id = id_filter(r#""abc""#).unwrap();
        assert_eq!(string_id.get("_id"), Some(&Bson::String("abc".into())));
        let oid = id_filter(r#"{"$oid":"65f0c2a1b4d3e4f5a6b7c8d9"}"#).unwrap();
        assert!(matches!(oid.get("_id"), Some(Bson::ObjectId(_))));
        assert!(id_filter("  ").is_err());
    }

    #[test]
    fn mongo_live_roundtrip() {
        let Some(opts) = live_opts() else {
            return;
        };
        let session = MongoSession::connect(&opts).expect("connect");
        assert!(!session.list_databases().expect("dbs").is_empty());
        let db = std::env::var("MYCAT_MONGO_DB").unwrap_or_else(|_| "mycat_test".into());

        let insert = session
            .insert_document(&db, "mycat_smoke", r#"{"name":"mongo","n":1}"#)
            .expect("insert");
        let id = serde_json::to_string(&insert).unwrap();

        let page = session
            .find_page(&db, "mycat_smoke", "{}", None, 1, 20)
            .expect("find");
        assert!(page.total >= 1);
        assert!(page.documents.iter().any(|d| d.get("name") == Some(&json!("mongo"))));

        let updated = session
            .replace_document(
                &db,
                "mycat_smoke",
                &id,
                r#"{"name":"mongo","n":2}"#,
            )
            .expect("replace");
        assert_eq!(updated, 1);

        let result = session
            .run_command(&db, r#"{"count":"mycat_smoke"}"#)
            .expect("count");
        assert!(result.value.get("n").is_some() || result.value.get("ok").is_some());

        let deleted = session
            .delete_document(&db, "mycat_smoke", &id)
            .expect("delete");
        assert_eq!(deleted, 1);
    }
}
