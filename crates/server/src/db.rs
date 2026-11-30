//! SQLite-format database via the pure-Rust `turso_core` engine.
//!
//! One dedicated OS thread owns the connection. Async callers send closures over a channel
//! and await the result ([`Db::call`]). Closures receive a [`Conn`] with small typed helpers
//! (`query`, `execute`, `transaction`). Schema migrations are versioned (see `MIGRATIONS`).

use std::num::NonZero;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, anyhow, bail};
use turso_core::{Connection, Database, IO, PlatformIO, SqliteDialect, StepResult, Value};

pub type Result<T> = anyhow::Result<T>;

/// A SQL value (owned).
#[derive(Debug, Clone, PartialEq)]
pub enum V {
    Null,
    Int(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl From<&str> for V {
    fn from(s: &str) -> Self {
        V::Text(s.to_string())
    }
}
impl From<String> for V {
    fn from(s: String) -> Self {
        V::Text(s)
    }
}
impl From<&String> for V {
    fn from(s: &String) -> Self {
        V::Text(s.clone())
    }
}
impl From<i64> for V {
    fn from(i: i64) -> Self {
        V::Int(i)
    }
}
impl From<u32> for V {
    fn from(i: u32) -> Self {
        V::Int(i as i64)
    }
}
impl From<usize> for V {
    fn from(i: usize) -> Self {
        V::Int(i as i64)
    }
}
impl From<bool> for V {
    fn from(b: bool) -> Self {
        V::Int(b as i64)
    }
}
impl From<f64> for V {
    fn from(f: f64) -> Self {
        V::Real(f)
    }
}
impl From<Vec<u8>> for V {
    fn from(b: Vec<u8>) -> Self {
        V::Blob(b)
    }
}
impl<T: Into<V>> From<Option<T>> for V {
    fn from(o: Option<T>) -> Self {
        o.map_or(V::Null, Into::into)
    }
}
impl From<&serde_json::Value> for V {
    fn from(v: &serde_json::Value) -> Self {
        V::Text(v.to_string())
    }
}

impl V {
    fn into_turso(self) -> Result<Value> {
        Ok(match self {
            V::Null => Value::Null,
            V::Int(i) => Value::from_i64(i),
            V::Real(f) => Value::from_f64(f),
            V::Text(s) => Value::from_text(s),
            V::Blob(b) => Value::from_slice(&b).map_err(|e| anyhow!("blob alloc: {e:?}"))?,
        })
    }
    fn from_turso(v: &Value) -> V {
        match v {
            Value::Null => V::Null,
            Value::Text(_) => V::Text(v.to_text().unwrap_or_default().to_string()),
            Value::Blob(_) => V::Blob(v.to_blob().unwrap_or_default().to_vec()),
            Value::Numeric(_) => match v.as_int() {
                Some(i) => V::Int(i),
                None => V::Real(v.as_float()),
            },
        }
    }
}

/// Build a parameter list: `params![a, b, c]`.
#[macro_export]
macro_rules! params {
    () => { Vec::<$crate::db::V>::new() };
    ($($x:expr),+ $(,)?) => { vec![$($crate::db::V::from($x)),+] };
}

/// One result row.
#[derive(Debug, Clone)]
pub struct Row(pub Vec<V>);

impl Row {
    pub fn get(&self, i: usize) -> &V {
        self.0.get(i).unwrap_or(&V::Null)
    }
    pub fn text(&self, i: usize) -> String {
        self.opt_text(i).unwrap_or_default()
    }
    pub fn opt_text(&self, i: usize) -> Option<String> {
        match self.get(i) {
            V::Text(s) => Some(s.clone()),
            V::Int(n) => Some(n.to_string()),
            V::Real(f) => Some(f.to_string()),
            V::Blob(b) => Some(String::from_utf8_lossy(b).into_owned()),
            V::Null => None,
        }
    }
    pub fn int(&self, i: usize) -> i64 {
        self.opt_int(i).unwrap_or(0)
    }
    pub fn opt_int(&self, i: usize) -> Option<i64> {
        match self.get(i) {
            V::Int(n) => Some(*n),
            V::Real(f) => Some(*f as i64),
            V::Text(s) => s.parse().ok(),
            _ => None,
        }
    }
    pub fn bool(&self, i: usize) -> bool {
        self.int(i) != 0
    }
    pub fn blob(&self, i: usize) -> Vec<u8> {
        match self.get(i) {
            V::Blob(b) => b.clone(),
            V::Text(s) => s.as_bytes().to_vec(),
            _ => Vec::new(),
        }
    }
    /// Parse a JSON text column.
    pub fn json<T: serde::de::DeserializeOwned>(&self, i: usize) -> Result<T> {
        let s = self.text(i);
        serde_json::from_str(&s).with_context(|| format!("invalid JSON in column {i}"))
    }
}

/// The connection, only usable on the database thread.
pub struct Conn {
    conn: Arc<Connection>,
    io: Arc<dyn IO>,
    in_tx: bool,
}

impl Conn {
    fn open(path: &Path) -> Result<Conn> {
        let io: Arc<dyn IO> = Arc::new(PlatformIO::new().map_err(|e| anyhow!("io init: {e}"))?);
        let path_str = path
            .to_str()
            .ok_or_else(|| anyhow!("database path is not UTF-8"))?;
        let db = Database::open_file(io.clone(), path_str, Arc::new(SqliteDialect))
            .map_err(|e| anyhow!("open database {}: {e}", path.display()))?;
        let conn = db.connect().map_err(|e| anyhow!("connect: {e}"))?;
        Ok(Conn {
            conn,
            io,
            in_tx: false,
        })
    }

    fn run(&self, sql: &str, params: Vec<V>, mut on_row: impl FnMut(Row)) -> Result<()> {
        let mut stmt = self
            .conn
            .prepare(sql)
            .map_err(|e| anyhow!("prepare `{sql}`: {e}"))?;
        for (i, p) in params.into_iter().enumerate() {
            let idx = NonZero::new(i + 1).expect("index > 0");
            stmt.bind_at(idx, p.into_turso()?)
                .map_err(|e| anyhow!("bind: {e}"))?;
        }
        let mut busy_spins = 0u32;
        loop {
            match stmt.step().map_err(|e| anyhow!("`{sql}`: {e}"))? {
                StepResult::Row => {
                    if let Some(r) = stmt.row() {
                        on_row(Row(r.get_values().map(V::from_turso).collect()));
                    }
                }
                StepResult::Done => return Ok(()),
                StepResult::IO | StepResult::Yield => {
                    self.io.step().map_err(|e| anyhow!("io: {e}"))?;
                }
                StepResult::Sleep { duration } => {
                    std::thread::sleep(duration.min(std::time::Duration::from_millis(50)));
                    self.io.step().map_err(|e| anyhow!("io: {e}"))?;
                }
                StepResult::Busy => {
                    busy_spins += 1;
                    if busy_spins > 500 {
                        bail!("database busy");
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                StepResult::Interrupt => bail!("statement interrupted"),
            }
        }
    }

    /// Run a query and collect all rows.
    pub fn query(&self, sql: &str, params: Vec<V>) -> Result<Vec<Row>> {
        let mut rows = Vec::new();
        self.run(sql, params, |r| rows.push(r))?;
        Ok(rows)
    }

    /// First row of a query, if any.
    pub fn query_one(&self, sql: &str, params: Vec<V>) -> Result<Option<Row>> {
        Ok(self.query(sql, params)?.into_iter().next())
    }

    /// Single integer result (e.g. `SELECT COUNT(*)`).
    pub fn query_int(&self, sql: &str, params: Vec<V>) -> Result<i64> {
        Ok(self.query_one(sql, params)?.map(|r| r.int(0)).unwrap_or(0))
    }

    /// Execute a statement; returns the number of changed rows.
    pub fn execute(&self, sql: &str, params: Vec<V>) -> Result<u64> {
        self.run(sql, params, |_| {})?;
        Ok(self.conn.changes().max(0) as u64)
    }

    /// Execute several statements without parameters.
    pub fn batch(&self, sql: &str) -> Result<()> {
        self.conn.execute(sql).map_err(|e| anyhow!("batch: {e}"))
    }

    /// Run `f` inside a transaction; commits on Ok, rolls back on Err. Nested calls join
    /// the outer transaction.
    pub fn transaction<T>(&mut self, f: impl FnOnce(&mut Conn) -> Result<T>) -> Result<T> {
        if self.in_tx {
            return f(self);
        }
        self.execute("BEGIN IMMEDIATE", vec![])?;
        self.in_tx = true;
        let res = f(self);
        self.in_tx = false;
        match res {
            Ok(v) => {
                if let Err(e) = self.execute("COMMIT", vec![]) {
                    let _ = self.execute("ROLLBACK", vec![]);
                    return Err(e);
                }
                Ok(v)
            }
            Err(e) => {
                let _ = self.execute("ROLLBACK", vec![]);
                Err(e)
            }
        }
    }

    fn ensure_no_tx(&mut self) {
        if self.in_tx {
            self.in_tx = false;
            let _ = self.execute("ROLLBACK", vec![]);
        }
    }
}

type Task = Box<dyn FnOnce(&mut Conn) + Send + 'static>;

/// Async handle to the database thread. Cheap to clone.
#[derive(Clone)]
pub struct Db {
    tx: std::sync::mpsc::Sender<Task>,
}

impl Db {
    /// Open (or create) the database file and run migrations.
    pub async fn open(path: &Path) -> Result<Db> {
        let path = path.to_path_buf();
        let (tx, rx) = std::sync::mpsc::channel::<Task>();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel::<Result<()>>();
        std::thread::Builder::new()
            .name("mecofax-db".into())
            .spawn(move || {
                let opened = std::panic::catch_unwind(|| {
                    Conn::open(&path).and_then(|mut c| {
                        migrate(&mut c)?;
                        Ok(c)
                    })
                })
                .unwrap_or_else(|_| Err(anyhow!("database engine panicked while opening (is the file locked by a running MecoFax?)")));
                let mut conn = match opened {
                    Ok(c) => {
                        let _ = ready_tx.send(Ok(()));
                        c
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                while let Ok(task) = rx.recv() {
                    let r =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| task(&mut conn)));
                    if r.is_err() {
                        tracing::error!("database task panicked");
                        conn.ensure_no_tx();
                    }
                }
                let _ = conn.conn.close();
            })
            .context("spawn database thread")?;
        ready_rx
            .await
            .map_err(|_| anyhow!("database thread died"))??;
        Ok(Db { tx })
    }

    /// Run a closure on the database thread.
    pub async fn call<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Conn) -> Result<T> + Send + 'static,
    {
        let (rtx, rrx) = tokio::sync::oneshot::channel();
        self.tx
            .send(Box::new(move |c: &mut Conn| {
                let _ = rtx.send(f(c));
            }))
            .map_err(|_| anyhow!("database closed"))?;
        rrx.await.map_err(|_| anyhow!("database task failed"))?
    }

    pub async fn query(&self, sql: &'static str, params: Vec<V>) -> Result<Vec<Row>> {
        self.call(move |c| c.query(sql, params)).await
    }
    pub async fn query_one(&self, sql: &'static str, params: Vec<V>) -> Result<Option<Row>> {
        self.call(move |c| c.query_one(sql, params)).await
    }
    pub async fn execute(&self, sql: &'static str, params: Vec<V>) -> Result<u64> {
        self.call(move |c| c.execute(sql, params)).await
    }
    /// Owned-SQL variants for dynamically built queries.
    pub async fn query_dyn(&self, sql: String, params: Vec<V>) -> Result<Vec<Row>> {
        self.call(move |c| c.query(&sql, params)).await
    }
    pub async fn query_int_dyn(&self, sql: String, params: Vec<V>) -> Result<i64> {
        self.call(move |c| c.query_int(&sql, params)).await
    }

    // ---- key/value helpers ----
    pub async fn kv_get(&self, key: &str) -> Result<Option<String>> {
        let key = key.to_string();
        self.call(move |c| {
            Ok(
                c.query_one("SELECT value FROM kv WHERE key = ?", params![key])?
                    .map(|r| r.text(0)),
            )
        })
        .await
    }
    pub async fn kv_set(&self, key: &str, value: String) -> Result<()> {
        let key = key.to_string();
        self.call(move |c| {
            c.transaction(|c| {
                c.execute("DELETE FROM kv WHERE key = ?", params![key.clone()])?;
                c.execute(
                    "INSERT INTO kv (key, value) VALUES (?, ?)",
                    params![key, value],
                )?;
                Ok(())
            })
        })
        .await
    }
}

/// Versioned schema migrations. Never edit an applied entry; append new ones.
const MIGRATIONS: &[&str] = &[
    // 1: initial schema
    r#"
    CREATE TABLE kv (key TEXT PRIMARY KEY, value TEXT NOT NULL);
    CREATE TABLE users (
        id TEXT PRIMARY KEY, username TEXT NOT NULL UNIQUE, password_hash TEXT NOT NULL,
        display_name TEXT, email TEXT, role TEXT NOT NULL, language TEXT, created_at TEXT NOT NULL
    );
    CREATE TABLE sessions (
        token_hash TEXT PRIMARY KEY, user_id TEXT NOT NULL, created_at TEXT NOT NULL,
        expires_at INTEGER NOT NULL, last_seen INTEGER NOT NULL, remember INTEGER NOT NULL
    );
    CREATE TABLE api_tokens (
        id TEXT PRIMARY KEY, user_id TEXT NOT NULL, name TEXT NOT NULL, prefix TEXT NOT NULL,
        token_hash TEXT NOT NULL UNIQUE, created_at TEXT NOT NULL, last_used_at TEXT, expires_at TEXT
    );
    CREATE TABLE sip_accounts (id TEXT PRIMARY KEY, position INTEGER NOT NULL, data TEXT NOT NULL);
    CREATE TABLE uploads (
        id TEXT PRIMARY KEY, filename TEXT NOT NULL, kind TEXT NOT NULL, size INTEGER NOT NULL,
        source_pages INTEGER NOT NULL, created_at TEXT NOT NULL, created_by TEXT, sha256 TEXT NOT NULL
    );
    CREATE TABLE drafts (
        id TEXT PRIMARY KEY, created_by TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL, data TEXT NOT NULL
    );
    CREATE TABLE jobs (
        id TEXT PRIMARY KEY, status TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
        created_by TEXT, number TEXT NOT NULL, name TEXT NOT NULL, subject TEXT NOT NULL,
        due_at INTEGER, data TEXT NOT NULL
    );
    CREATE INDEX jobs_status ON jobs (status);
    CREATE TABLE faxes (
        id TEXT PRIMARY KEY, received_at TEXT NOT NULL, caller TEXT NOT NULL, caller_name TEXT NOT NULL,
        remote_id TEXT NOT NULL, note TEXT NOT NULL, number_id TEXT, is_read INTEGER NOT NULL,
        archived INTEGER NOT NULL, starred INTEGER NOT NULL, data TEXT NOT NULL
    );
    CREATE INDEX faxes_received ON faxes (received_at);
    CREATE TABLE contacts (
        id TEXT PRIMARY KEY, name TEXT NOT NULL, favorite INTEGER NOT NULL, search TEXT NOT NULL, data TEXT NOT NULL
    );
    CREATE TABLE forward_rules (id TEXT PRIMARY KEY, position INTEGER NOT NULL, data TEXT NOT NULL);
    CREATE TABLE journal (
        id TEXT PRIMARY KEY, at TEXT NOT NULL, direction TEXT NOT NULL, result TEXT NOT NULL,
        search TEXT NOT NULL, data TEXT NOT NULL
    );
    CREATE INDEX journal_at ON journal (at);
    "#,
];

fn migrate(c: &mut Conn) -> Result<()> {
    c.batch("CREATE TABLE IF NOT EXISTS schema_version (version INTEGER NOT NULL)")?;
    let current = c.query_int(
        "SELECT COALESCE(MAX(version), 0) FROM schema_version",
        vec![],
    )? as usize;
    if current > MIGRATIONS.len() {
        bail!("database schema version {current} is newer than this MecoFax build supports");
    }
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(current) {
        let version = i + 1;
        tracing::info!(version, "applying database migration");
        c.transaction(|c| {
            for stmt in sql.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                c.execute(stmt, vec![])
                    .with_context(|| format!("migration {version}"))?;
            }
            c.execute(
                "INSERT INTO schema_version (version) VALUES (?)",
                params![version],
            )?;
            Ok(())
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn temp_db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).await.unwrap();
        (dir, db)
    }

    #[tokio::test]
    async fn insert_select_update() {
        let (_d, db) = temp_db().await;
        db.execute(
            "INSERT INTO contacts (id, name, favorite, search, data) VALUES (?, ?, ?, ?, ?)",
            params!["a", "Müller GmbH", true, "müller", "{\"x\":1}"],
        )
        .await
        .unwrap();
        let rows = db
            .query(
                "SELECT id, name, favorite, data FROM contacts WHERE search LIKE ?",
                params!["%ller%"],
            )
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text(1), "Müller GmbH");
        assert!(rows[0].bool(2));
        let v: serde_json::Value = rows[0].json(3).unwrap();
        assert_eq!(v["x"], 1);
        let n = db
            .execute(
                "UPDATE contacts SET name = ? WHERE id = ?",
                params!["B", "a"],
            )
            .await
            .unwrap();
        assert_eq!(n, 1);
        let r = db
            .query_one("SELECT name FROM contacts WHERE id = ?", params!["a"])
            .await
            .unwrap()
            .unwrap();
        assert_eq!(r.text(0), "B");
        assert!(
            db.query_one("SELECT name FROM contacts WHERE id = ?", params!["zz"])
                .await
                .unwrap()
                .is_none()
        );
        // NULL + blobs + order/limit/offset
        db.execute(
            "INSERT INTO uploads (id, filename, kind, size, source_pages, created_at, created_by, sha256) VALUES (?,?,?,?,?,?,?,?)",
            params!["u1", "f.pdf", "pdf", 10i64, 2i64, "2026", Option::<String>::None, "h"],
        )
        .await
        .unwrap();
        let r = db
            .query_one("SELECT created_by, size FROM uploads", vec![])
            .await
            .unwrap()
            .unwrap();
        assert_eq!(r.opt_text(0), None);
        assert_eq!(r.int(1), 10);
    }

    #[tokio::test]
    async fn transactions_commit_and_rollback() {
        let (_d, db) = temp_db().await;
        db.call(|c| {
            c.transaction(|c| {
                c.execute("INSERT INTO kv (key, value) VALUES ('a', '1')", vec![])?;
                c.execute("INSERT INTO kv (key, value) VALUES ('b', '2')", vec![])?;
                Ok(())
            })
        })
        .await
        .unwrap();
        let r = db
            .call(|c| {
                c.transaction(|c| -> Result<()> {
                    c.execute("INSERT INTO kv (key, value) VALUES ('c', '3')", vec![])?;
                    bail!("boom")
                })
            })
            .await;
        assert!(r.is_err());
        let n = db
            .call(|c| c.query_int("SELECT COUNT(*) FROM kv", vec![]))
            .await
            .unwrap();
        assert_eq!(n, 2);
        // unique constraint violation inside transaction rolls back everything
        let r = db
            .call(|c| {
                c.transaction(|c| {
                    c.execute("INSERT INTO kv (key, value) VALUES ('d', '4')", vec![])?;
                    c.execute("INSERT INTO kv (key, value) VALUES ('a', 'dup')", vec![])?;
                    Ok(())
                })
            })
            .await;
        assert!(r.is_err());
        assert_eq!(db.kv_get("d").await.unwrap(), None);
        db.kv_set("a", "x".into()).await.unwrap();
        assert_eq!(db.kv_get("a").await.unwrap().as_deref(), Some("x"));
    }

    #[tokio::test]
    async fn concurrent_callers_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.db");
        {
            let db = Db::open(&path).await.unwrap();
            let mut handles = Vec::new();
            for i in 0..50 {
                let db = db.clone();
                handles.push(tokio::spawn(async move {
                    db.execute(
                        "INSERT INTO forward_rules (id, position, data) VALUES (?, ?, ?)",
                        params![format!("r{i}"), i as i64, "{}"],
                    )
                    .await
                    .unwrap();
                    db.query_int_dyn("SELECT COUNT(*) FROM forward_rules".into(), vec![])
                        .await
                        .unwrap()
                }));
            }
            for h in handles {
                assert!(h.await.unwrap() >= 1);
            }
            // panicking task does not kill the thread
            let r = db.call(|_c| -> Result<()> { panic!("test panic") }).await;
            assert!(r.is_err());
        }
        // Give the old thread time to close the connection.
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let db = Db::open(&path).await.unwrap();
        let n = db
            .query_int_dyn("SELECT COUNT(*) FROM forward_rules".into(), vec![])
            .await
            .unwrap();
        assert_eq!(n, 50);
        let rows = db
            .query(
                "SELECT id FROM forward_rules ORDER BY position DESC LIMIT 5 OFFSET 1",
                vec![],
            )
            .await
            .unwrap();
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].text(0), "r48");
    }
}
