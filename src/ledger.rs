//! Durable history, separate from the disposable search index.
use super::*;
use rusqlite::{Connection, OptionalExtension, params};

// SQLite's journal mode transition needs an exclusive lock and can
// return BUSY immediately even with a busy handler. Call under init.lock.
pub fn enable_wal(db: &Connection) -> Result<()> {
    let mode: String = db.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
    if mode != "wal" {
        db.pragma_update(None, "journal_mode", "WAL")?;
    }
    Ok(())
}
pub(crate) fn open(path: &Path) -> Result<Connection> {
    fs::create_dir_all(path.parent().context("Missing SQLite parent")?)?;
    let _init = storage::lock(&path.with_extension("init.lock"), true)?;
    let db = Connection::open(path)?;
    db.busy_timeout(std::time::Duration::from_secs(30))?;
    enable_wal(&db)?;
    db.execute_batch("PRAGMA synchronous=FULL;
        CREATE TABLE IF NOT EXISTS history(kind TEXT NOT NULL,id TEXT NOT NULL,body TEXT NOT NULL,UNIQUE(kind,id));")?;
    Ok(db)
}
pub fn logged<T: Record>() -> bool {
    matches!(T::FILE, "reasoning_traces.jsonl" | "audit_events.jsonl")
}
const PUT: &str = "INSERT INTO history(kind,id,body) VALUES(?1,?2,?3)
        ON CONFLICT(kind,id) DO UPDATE SET body=excluded.body";
fn path(store: &Store) -> PathBuf {
    store.0.join("graph_store/history.sqlite3")
}
pub fn append<T: Record>(store: &Store, items: &[T]) -> Result<()> {
    let mut db = open(&path(store))?;
    let tx = db.transaction()?;
    {
        let mut insert = tx.prepare(PUT)?;
        for item in items {
            insert.execute(params![T::FILE, item.id(), serde_json::to_string(item)?])?;
        }
    }
    tx.commit()?;
    Ok(())
}
pub fn merge<T: Record>(store: &Store, items: Vec<T>) -> Result<Vec<T>> {
    if !logged::<T>() || !path(store).try_exists()? {
        return Ok(items);
    }
    let db = open(&path(store))?;
    let mut out: IndexMap<_, _> = items.into_iter().map(|i| (i.id().to_owned(), i)).collect();
    let mut stmt = db.prepare("SELECT id,body FROM history WHERE kind=?1 ORDER BY rowid")?;
    let mut rows = stmt.query([T::FILE])?;
    while let Some(r) = rows.next()? {
        out.insert(r.get(0)?, serde_json::from_str(&r.get::<_, String>(1)?)?);
    }
    Ok(out.into_values().collect())
}
fn read(db: &Connection, kind: &str, id: &str) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT body FROM history WHERE kind=?1 AND id=?2",
            [kind, id],
            |r| r.get(0),
        )
        .optional()?)
}
pub fn get<T: Record>(store: &Store, id: &str) -> Result<Option<T>> {
    if logged::<T>()
        && path(store).try_exists()?
        && let Some(body) = read(&open(&path(store))?, T::FILE, id)?
    {
        return Ok(Some(serde_json::from_str(&body)?));
    }
    Ok(None)
}
// Use the legacy hashed filename as the key and retain the per-key OS lock.
fn receipt_key(p: &Path) -> Result<(&str, &str)> {
    let dir = p.parent().context("Invalid receipt path")?;
    Ok((
        dir.file_name()
            .and_then(|x| x.to_str())
            .context("Invalid receipt namespace")?,
        p.file_name()
            .and_then(|x| x.to_str())
            .context("Invalid receipt key")?,
    ))
}
pub struct Receipts(std::sync::Mutex<Connection>);
impl Receipts {
    pub fn new(root: &Path) -> Result<Self> {
        Ok(Self(std::sync::Mutex::new(open(
            &root.join(".llm_kg/receipts.sqlite3"),
        )?)))
    }
    fn db(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.0
            .lock()
            .map_err(|_| anyhow::anyhow!("Receipt lock failure"))
    }
    pub fn get(&self, p: &Path) -> Result<Option<Value>> {
        let (kind, key) = receipt_key(p)?;
        if let Some(s) = read(&*self.db()?, kind, key)? {
            return Ok(Some(serde_json::from_str(&s)?));
        }
        if p.try_exists()? {
            return Ok(Some(serde_json::from_slice(&fs::read(p)?)?));
        }
        Ok(None)
    }
    pub fn save(&self, p: &Path, v: &Value) -> Result<()> {
        let (kind, key) = receipt_key(p)?;
        self.db()?.execute(PUT, params![kind, key, v.to_string()])?;
        Ok(())
    }
}

impl Store {
    /// Export the merged ledger for older readers without modifying the source.
    pub fn export_history(&self, dest: &Path) -> Result<()> {
        ensure!(!dest.try_exists()?, "Export destination must be new");
        fs::create_dir_all(dest)?;
        fn export<T: Record>(s: &Store, d: &Path) -> Result<()> {
            let mut buf = vec![];
            for row in s.load::<T>()? {
                serde_json::to_writer(&mut buf, &row)?;
                buf.push(b'\n');
            }
            storage::atomic(&d.join("graph_store").join(T::FILE), &buf)
        }
        export::<ReasoningTrace>(self, dest)?;
        export::<AuditEvent>(self, dest)?;
        let root = self.0.join(".llm_kg");
        for namespace in ["operations", "rpc_operations"] {
            let dir = root.join(namespace);
            if dir.try_exists()? {
                for item in fs::read_dir(dir)? {
                    let item = item?;
                    if item.file_type()?.is_file()
                        && item.path().extension().is_some_and(|x| x == "json")
                    {
                        storage::atomic(
                            &dest.join(".llm_kg").join(namespace).join(item.file_name()),
                            &fs::read(item.path())?,
                        )?;
                    }
                }
            }
        }
        let receipts = root.join("receipts.sqlite3");
        if receipts.try_exists()? {
            let db = open(&receipts)?;
            let mut stmt = db.prepare("SELECT kind,id,body FROM history")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let kind: String = r.get(0)?;
                let key: String = r.get(1)?;
                ensure!(
                    matches!(kind.as_str(), "operations" | "rpc_operations")
                        && key.ends_with(".json")
                        && !key.contains(['/', '\\']),
                    "Bad receipt key"
                );
                storage::atomic(
                    &dest.join(".llm_kg").join(kind).join(key),
                    r.get::<_, String>(2)?.as_bytes(),
                )?;
            }
        }
        Ok(())
    }
}
