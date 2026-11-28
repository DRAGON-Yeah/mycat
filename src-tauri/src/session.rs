use crate::adapters::mongo_adapter::MongoSession;
use crate::adapters::redis_adapter::RedisSession;
use crate::adapters::{connect, ConnectOpts, DriverSession};
use crate::error::{AppError, AppResult};
use crate::meta::MetaDb;
use crate::tunnel::{SshParams, SshTunnel};
use crate::vault;
use rusqlite::InterruptHandle;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

enum SessionKind {
    Sql(Box<dyn DriverSession>),
    Redis(RedisSession),
    Mongo(MongoSession),
}

struct LiveSession {
    kind: SessionKind,
    _tunnel: Option<SshTunnel>,
}

pub struct SessionPool {
    /// 每个连接独立加锁：慢查询只阻塞同一连接，不会卡住其它连接/全局表
    sessions: Mutex<HashMap<String, Arc<Mutex<LiveSession>>>>,
    /// Resolved opts for side-channel KILL / pg_cancel (tunnel-rewritten).
    cancel_opts: Mutex<HashMap<String, ConnectOpts>>,
    /// Original opts used to open the session; lets `open` be idempotent.
    open_opts: Mutex<HashMap<String, ConnectOpts>>,
    /// connection_id → backend pid while a query is running (0 = sqlite / unknown).
    active_pids: Mutex<HashMap<String, i64>>,
    /// SQLite interrupt handles (callable while Connection is busy).
    sqlite_interrupts: Mutex<HashMap<String, InterruptHandle>>,
    /// connection_id 集合：批量执行 SQL 文件时被请求停止。
    batch_cancel: Mutex<HashSet<String>>,
}

impl SessionPool {
    pub fn new() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            cancel_opts: Mutex::new(HashMap::new()),
            open_opts: Mutex::new(HashMap::new()),
            active_pids: Mutex::new(HashMap::new()),
            sqlite_interrupts: Mutex::new(HashMap::new()),
            batch_cancel: Mutex::new(HashSet::new()),
        }
    }

    pub fn test_connect(opts: &ConnectOpts) -> AppResult<()> {
        let (resolved, _tunnel) = resolve_with_tunnel(opts.clone())?;
        if resolved.engine == "redis" {
            let session = RedisSession::connect(&resolved)?;
            session.ping()?;
            return Ok(());
        }
        if is_mongo_engine(&resolved.engine) {
            // mongodb 的 sync API 内部使用 tokio block_on，不能跑在 Tauri 的异步线程上，
            // 因此放到独立的 scoped 线程执行。
            run_mongo_blocking(|| MongoSession::connect(&resolved))?;
            return Ok(());
        }
        let _session = connect(&resolved)?;
        Ok(())
    }

    pub fn open(&self, connection_id: &str, opts: ConnectOpts) -> AppResult<()> {
        // Reuse a live session when the connection settings did not change: the UI
        // calls open_connection before every object-list refresh, and reconnecting
        // each time is slow (and resets PG search_path / MySQL USE).
        if self.can_reuse(connection_id, &opts) {
            return Ok(());
        }

        let (resolved, tunnel) = resolve_with_tunnel(opts.clone())?;
        let engine = resolved.engine.clone();
        let kind = if engine == "redis" {
            SessionKind::Redis(RedisSession::connect(&resolved)?)
        } else if is_mongo_engine(&engine) {
            SessionKind::Mongo(run_mongo_blocking(|| MongoSession::connect(&resolved))?)
        } else {
            SessionKind::Sql(connect(&resolved)?)
        };

        // Capture SQLite interrupt handle before moving session into the pool.
        let sqlite_ih = match &kind {
            SessionKind::Sql(session) if engine == "sqlite" => session.sqlite_interrupt_handle(),
            _ => None,
        };

        let mut guard = self
            .sessions
            .lock()
            .map_err(|_| AppError::Message("session lock".into()))?;
        guard.insert(
            connection_id.to_string(),
            Arc::new(Mutex::new(LiveSession {
                kind,
                _tunnel: tunnel,
            })),
        );
        drop(guard);

        let mut opts_guard = self
            .cancel_opts
            .lock()
            .map_err(|_| AppError::Message("cancel opts lock".into()))?;
        opts_guard.insert(connection_id.to_string(), resolved);
        drop(opts_guard);

        if let Some(ih) = sqlite_ih {
            let mut map = self
                .sqlite_interrupts
                .lock()
                .map_err(|_| AppError::Message("interrupt lock".into()))?;
            map.insert(connection_id.to_string(), ih);
        }

        if let Ok(mut map) = self.open_opts.lock() {
            map.insert(connection_id.to_string(), opts);
        }

        Ok(())
    }

    /// True when the pooled session was opened with the same settings and is alive.
    fn can_reuse(&self, connection_id: &str, opts: &ConnectOpts) -> bool {
        let engine = {
            let Ok(map) = self.open_opts.lock() else {
                return false;
            };
            match map.get(connection_id) {
                Some(opened) if opened == opts => opened.engine.clone(),
                _ => return false,
            }
        };
        if engine == "redis" {
            self.with_redis(connection_id, |session| session.ping())
                .is_ok()
        } else if is_mongo_engine(&engine) {
            self.with_mongo(connection_id, |session| session.ping())
                .is_ok()
        } else {
            self.with_session(connection_id, |session| session.ping())
                .is_ok()
        }
    }

    pub fn close(&self, connection_id: &str) -> AppResult<()> {
        let mut guard = self
            .sessions
            .lock()
            .map_err(|_| AppError::Message("session lock".into()))?;
        guard.remove(connection_id);
        drop(guard);
        if let Ok(mut m) = self.cancel_opts.lock() {
            m.remove(connection_id);
        }
        if let Ok(mut m) = self.open_opts.lock() {
            m.remove(connection_id);
        }
        if let Ok(mut m) = self.active_pids.lock() {
            m.remove(connection_id);
        }
        if let Ok(mut m) = self.sqlite_interrupts.lock() {
            m.remove(connection_id);
        }
        if let Ok(mut m) = self.batch_cancel.lock() {
            m.remove(connection_id);
        }
        Ok(())
    }

    pub fn with_session<R>(
        &self,
        connection_id: &str,
        f: impl FnOnce(&dyn DriverSession) -> AppResult<R>,
    ) -> AppResult<R> {
        // 只在取句柄时持有全局表锁，真正的 I/O 在连接自己的锁内执行
        let handle = {
            let guard = self
                .sessions
                .lock()
                .map_err(|_| AppError::Message("session lock".into()))?;
            guard
                .get(connection_id)
                .cloned()
                .ok_or_else(|| AppError::Message("连接未打开".into()))?
        };
        let live = handle
            .lock()
            .map_err(|_| AppError::Message("session busy".into()))?;
        match &live.kind {
            SessionKind::Sql(session) => f(session.as_ref()),
            SessionKind::Redis(_) => Err(AppError::Message(
                "该连接不是 SQL 引擎，请使用 Redis 工作台".into(),
            )),
            SessionKind::Mongo(_) => Err(AppError::Message(
                "该连接不是 SQL 引擎，请使用 MongoDB 工作台".into(),
            )),
        }
    }

    /// Run a closure against a Redis session. SQL connections return a clear error.
    pub fn with_redis<R>(
        &self,
        connection_id: &str,
        f: impl FnOnce(&RedisSession) -> AppResult<R>,
    ) -> AppResult<R> {
        let handle = {
            let guard = self
                .sessions
                .lock()
                .map_err(|_| AppError::Message("session lock".into()))?;
            guard
                .get(connection_id)
                .cloned()
                .ok_or_else(|| AppError::Message("连接未打开".into()))?
        };
        let live = handle
            .lock()
            .map_err(|_| AppError::Message("session busy".into()))?;
        match &live.kind {
            SessionKind::Redis(session) => f(session),
            SessionKind::Sql(_) => Err(AppError::Message("该连接不是 Redis 引擎".into())),
            SessionKind::Mongo(_) => Err(AppError::Message("该连接不是 Redis 引擎".into())),
        }
    }

    /// Run a closure against a MongoDB session. SQL/Redis connections return a clear error.
    pub fn with_mongo<R: Send>(
        &self,
        connection_id: &str,
        f: impl FnOnce(&MongoSession) -> AppResult<R> + Send,
    ) -> AppResult<R> {
        let handle = {
            let guard = self
                .sessions
                .lock()
                .map_err(|_| AppError::Message("session lock".into()))?;
            guard
                .get(connection_id)
                .cloned()
                .ok_or_else(|| AppError::Message("连接未打开".into()))?
        };
        let live = handle
            .lock()
            .map_err(|_| AppError::Message("session busy".into()))?;
        let session = match &live.kind {
            SessionKind::Mongo(session) => session,
            SessionKind::Sql(_) | SessionKind::Redis(_) => {
                return Err(AppError::Message("该连接不是 MongoDB 引擎".into()));
            }
        };
        run_mongo_blocking(move || f(session))
    }

    /// Capture backend pid before a long-running execute (call while session is idle).
    pub fn begin_query(&self, connection_id: &str) -> AppResult<()> {
        let engine = self
            .open_opts
            .lock()
            .ok()
            .and_then(|map| map.get(connection_id).map(|opts| opts.engine.clone()))
            .unwrap_or_default();
        if engine == "redis" || is_mongo_engine(&engine) {
            let mut pids = self
                .active_pids
                .lock()
                .map_err(|_| AppError::Message("cancel lock".into()))?;
            pids.insert(connection_id.to_string(), 0);
            return Ok(());
        }
        let pid = self.with_session(connection_id, |s| s.backend_pid())?;
        let mut pids = self
            .active_pids
            .lock()
            .map_err(|_| AppError::Message("cancel lock".into()))?;
        pids.insert(connection_id.to_string(), pid.unwrap_or(0));
        Ok(())
    }

    pub fn end_query(&self, connection_id: &str) {
        if let Ok(mut pids) = self.active_pids.lock() {
            pids.remove(connection_id);
        }
    }

    /// 批量执行开始：清掉上一次的停止标记。
    pub fn begin_batch(&self, connection_id: &str) {
        if let Ok(mut flags) = self.batch_cancel.lock() {
            flags.remove(connection_id);
        }
    }

    /// 请求停止批量执行（当前语句跑完后生效）。
    pub fn cancel_batch(&self, connection_id: &str) {
        if let Ok(mut flags) = self.batch_cancel.lock() {
            flags.insert(connection_id.to_string());
        }
    }

    pub fn is_batch_cancelled(&self, connection_id: &str) -> bool {
        self.batch_cancel
            .lock()
            .map(|flags| flags.contains(connection_id))
            .unwrap_or(false)
    }

    pub fn clear_batch(&self, connection_id: &str) {
        if let Ok(mut flags) = self.batch_cancel.lock() {
            flags.remove(connection_id);
        }
    }

    /// Cancel in-flight query without taking the session lock (side channel / interrupt).
    pub fn cancel_query(&self, connection_id: &str) -> AppResult<()> {
        // SQLite: interrupt from another thread while Connection is busy.
        if let Ok(map) = self.sqlite_interrupts.lock() {
            if let Some(handle) = map.get(connection_id) {
                handle.interrupt();
                return Ok(());
            }
        }

        let engine = self
            .cancel_opts
            .lock()
            .ok()
            .and_then(|map| map.get(connection_id).map(|opts| opts.engine.clone()))
            .unwrap_or_default();
        if engine == "redis" {
            return Err(AppError::Message("Redis 命令不支持取消".into()));
        }
        if is_mongo_engine(&engine) {
            return Err(AppError::Message("MongoDB 操作不支持取消".into()));
        }

        let pid = {
            let pids = self
                .active_pids
                .lock()
                .map_err(|_| AppError::Message("cancel lock".into()))?;
            pids.get(connection_id).copied()
        };
        let Some(pid) = pid.filter(|p| *p > 0) else {
            return Err(AppError::Message("当前没有可取消的查询".into()));
        };

        let opts = {
            let map = self
                .cancel_opts
                .lock()
                .map_err(|_| AppError::Message("cancel opts lock".into()))?;
            map.get(connection_id)
                .cloned()
                .ok_or_else(|| AppError::Message("连接未打开".into()))?
        };

        let killer = connect(&opts)?;
        match opts.engine.as_str() {
            "mysql" => {
                let _ = killer.execute_sql(&format!("KILL QUERY {pid}"))?;
            }
            "postgres" => {
                let _ = killer.execute_sql(&format!("SELECT pg_cancel_backend({pid})"))?;
            }
            other => {
                return Err(AppError::Message(format!(
                    "引擎 {other} 暂不支持取消查询"
                )));
            }
        }
        Ok(())
    }
}

fn resolve_with_tunnel(mut opts: ConnectOpts) -> AppResult<(ConnectOpts, Option<SshTunnel>)> {
    if !opts.ssh_enabled.unwrap_or(false) {
        return Ok((opts, None));
    }
    if opts.engine == "sqlite" {
        return Err(AppError::Validation("SQLite 不支持 SSH Tunnel".into()));
    }

    let ssh_host = opts
        .ssh_host
        .clone()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::Validation("SSH 主机不能为空".into()))?;
    let ssh_port = opts.ssh_port.unwrap_or(22) as u16;
    let ssh_user = opts
        .ssh_user
        .clone()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::Validation("SSH 用户不能为空".into()))?;
    let ssh_password = opts
        .ssh_password
        .clone()
        .ok_or_else(|| AppError::Validation("SSH 密码不能为空".into()))?;
    let remote_host = opts
        .host
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "127.0.0.1".into());
    let remote_port = opts.port.unwrap_or(default_remote_port(&opts.engine)) as u16;

    let tunnel = SshTunnel::open(&SshParams {
        ssh_host,
        ssh_port,
        ssh_user,
        ssh_password,
        remote_host,
        remote_port,
    })?;

    opts.host = Some("127.0.0.1".into());
    opts.port = Some(i64::from(tunnel.local_port));
    opts.ssh_enabled = Some(false);
    opts.ssh_password = None;
    Ok((opts, Some(tunnel)))
}

/// MongoDB 的同步驱动内部会调用 tokio `block_on`；如果直接跑在 Tauri 的异步命令线程里
/// 会触发 "Cannot start a runtime from within a runtime"。在独立线程执行即可。
fn run_mongo_blocking<R: Send>(task: impl FnOnce() -> AppResult<R> + Send) -> AppResult<R> {
    std::thread::scope(|scope| {
        scope
            .spawn(task)
            .join()
            .map_err(|_| AppError::Message("MongoDB 工作线程异常退出".into()))?
    })
}

fn default_remote_port(engine: &str) -> i64 {
    match engine {
        "postgres" => 5432,
        "redis" => 6379,
        "mongodb" | "mongo" => 27017,
        _ => 3306,
    }
}

/// MongoDB 在连接池里与 SQL / Redis 完全分开；`mongo` 作为简写兼容导入的连接。
pub fn is_mongo_engine(engine: &str) -> bool {
    matches!(engine.trim().to_ascii_lowercase().as_str(), "mongodb" | "mongo")
}

pub fn opts_from_connection(db: &MetaDb, connection_id: &str) -> AppResult<ConnectOpts> {
    let record = db
        .get_connection(connection_id)?
        .ok_or_else(|| AppError::Message("连接不存在".into()))?;
    let password = match record.secret_ref.as_ref() {
        Some(secret_ref) => vault::get_secret(secret_ref)?,
        None => None,
    };
    let ssh_password = match record.secret_ref.as_ref() {
        Some(secret_ref) if record.ssh_enabled => {
            vault::get_secret(&format!("{secret_ref}:ssh"))?
        }
        _ => None,
    };
    Ok(ConnectOpts {
        engine: record.engine,
        host: record.host,
        port: record.port,
        database: record.database,
        user: record.user,
        password,
        ssl_mode: Some(record.ssl_mode),
        ssl_trust: Some(record.ssl_trust),
        ssh_enabled: Some(record.ssh_enabled),
        ssh_host: record.ssh_host,
        ssh_port: record.ssh_port,
        ssh_user: record.ssh_user,
        ssh_password,
    })
}

#[cfg(test)]
mod tests {
    use super::{default_remote_port, is_mongo_engine, run_mongo_blocking};
    use crate::adapters::mongo_adapter::MongoSession;
    use crate::adapters::ConnectOpts;

    #[test]
    fn redis_tunnel_default_port() {
        assert_eq!(default_remote_port("redis"), 6379);
        assert_eq!(default_remote_port("postgres"), 5432);
        assert_eq!(default_remote_port("mysql"), 3306);
        assert_eq!(default_remote_port("mongodb"), 27017);
    }

    #[test]
    fn mongo_engine_alias() {
        assert!(is_mongo_engine("mongodb"));
        assert!(is_mongo_engine(" Mongo "));
        assert!(!is_mongo_engine("mysql"));
        assert!(!is_mongo_engine("redis"));
    }

    /// Tauri 的 async 命令跑在 tokio 线程上；确认 MongoDB 同步驱动在独立线程里
    /// 只会返回连接错误，而不是因嵌套 block_on 触发 panic。
    #[test]
    fn mongo_connect_from_async_runtime_returns_error_not_panic() {
        let opts = ConnectOpts {
            engine: "mongodb".into(),
            host: Some("127.0.0.1".into()),
            port: Some(1),
            database: None,
            user: None,
            password: None,
            ssl_mode: Some("disable".into()),
            ssl_trust: Some(false),
            ssh_enabled: None,
            ssh_host: None,
            ssh_port: None,
            ssh_user: None,
            ssh_password: None,
        };
        let message = tauri::async_runtime::block_on(async {
            run_mongo_blocking(|| MongoSession::connect(&opts).map(|_| ()))
        })
        .unwrap_err()
        .to_string();
        assert_ne!(
            message, "MongoDB 工作线程异常退出",
            "sync driver panicked inside the worker thread"
        );
        assert!(message.contains("MongoDB"), "unexpected error: {message}");
    }
}
