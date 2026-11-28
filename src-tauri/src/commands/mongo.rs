use crate::adapters::mongo_adapter::{MongoCommandResult, MongoDocPage, MongoSession};
use crate::session::SessionPool;
use serde_json::Value;
use tauri::State;

fn required_db(database: &str) -> Result<&str, String> {
    let trimmed = database.trim();
    if trimmed.is_empty() {
        return Err("请先选择数据库".into());
    }
    Ok(trimmed)
}

#[tauri::command(async)]
pub fn mongo_list_databases(
    pool: State<'_, SessionPool>,
    connection_id: String,
) -> Result<Vec<String>, String> {
    pool.with_mongo(&connection_id, |session: &MongoSession| {
        session.list_databases()
    })
    .map_err(|err| err.to_string())
}

#[tauri::command(async)]
pub fn mongo_list_collections(
    pool: State<'_, SessionPool>,
    connection_id: String,
    database: String,
) -> Result<Vec<String>, String> {
    let database = required_db(&database)?;
    pool.with_mongo(&connection_id, |session| {
        session.list_collections(database)
    })
    .map_err(|err| err.to_string())
}

#[tauri::command(async)]
pub fn mongo_find_documents(
    pool: State<'_, SessionPool>,
    connection_id: String,
    database: String,
    collection: String,
    filter: String,
    sort: Option<String>,
    page: i64,
    page_size: i64,
) -> Result<MongoDocPage, String> {
    let database = required_db(&database)?;
    pool.with_mongo(&connection_id, |session| {
        session.find_page(
            database,
            &collection,
            &filter,
            sort.as_deref(),
            page,
            page_size,
        )
    })
    .map_err(|err| err.to_string())
}

#[tauri::command(async)]
pub fn mongo_insert_document(
    pool: State<'_, SessionPool>,
    connection_id: String,
    database: String,
    collection: String,
    document: String,
) -> Result<Value, String> {
    let database = required_db(&database)?;
    pool.with_mongo(&connection_id, |session| {
        session.insert_document(database, &collection, &document)
    })
    .map_err(|err| err.to_string())
}

#[tauri::command(async)]
pub fn mongo_replace_document(
    pool: State<'_, SessionPool>,
    connection_id: String,
    database: String,
    collection: String,
    id: String,
    document: String,
) -> Result<i64, String> {
    let database = required_db(&database)?;
    pool.with_mongo(&connection_id, |session| {
        session.replace_document(database, &collection, &id, &document)
    })
    .map_err(|err| err.to_string())
}

#[tauri::command(async)]
pub fn mongo_delete_document(
    pool: State<'_, SessionPool>,
    connection_id: String,
    database: String,
    collection: String,
    id: String,
) -> Result<i64, String> {
    let database = required_db(&database)?;
    pool.with_mongo(&connection_id, |session| {
        session.delete_document(database, &collection, &id)
    })
    .map_err(|err| err.to_string())}

#[tauri::command(async)]
pub fn mongo_run_command(
    pool: State<'_, SessionPool>,
    connection_id: String,
    database: String,
    command: String,
) -> Result<MongoCommandResult, String> {
    let database = required_db(&database)?;
    pool.with_mongo(&connection_id, |session| {
        session.run_command(database, &command)
    })
    .map_err(|err| err.to_string())
}
