//! Transaction time is when this workspace first recorded a version.
//! Fact validity is independent and uses half-open intervals.
use super::*;
use chrono::DateTime;
use rusqlite::{Connection, Transaction, params};
type Time = DateTime<Utc>;
fn path(s: &Store) -> PathBuf {
    s.0.join("graph_store/timeline.sqlite3")
}
fn db(s: &Store) -> Result<Connection> {
    let db = ledger::open(&path(s))?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS revisions(kind TEXT,id TEXT,seen INTEGER,body TEXT,PRIMARY KEY(kind,id,seen)) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS checkpoints(seen INTEGER PRIMARY KEY,generation TEXT NOT NULL);")?;
    Ok(db)
}
fn put<T: Record>(tx: &Transaction, seen: i64, items: &[T]) -> Result<()> {
    let mut add =
        tx.prepare_cached("INSERT OR REPLACE INTO revisions(kind,id,seen,body) VALUES(?,?,?,?)")?;
    for v in items {
        add.execute(params![T::FILE, v.id(), seen, serde_json::to_string(v)?])?;
    }
    Ok(())
}
fn checkpoint(s: &Store, tx: &Transaction, seen: i64) -> Result<()> {
    tx.execute(
        "INSERT INTO checkpoints VALUES(?,?)",
        params![seen, serde_json::to_string(&index::generation(&s.0)?)?],
    )?;
    Ok(())
}
fn next(tx: &Transaction) -> Result<i64> {
    let last: i64 = tx.query_row("SELECT coalesce(max(seen),0) FROM checkpoints", [], |r| {
        r.get(0)
    })?;
    Ok(Utc::now().timestamp_micros().max(last + 1))
}
pub fn baseline(s: &Store) -> Result<()> {
    let mut db = db(s)?;
    let tx = db.transaction()?;
    let seen = next(&tx)?;
    let current = serde_json::to_string(&index::generation(&s.0)?)?;
    let old: Option<String> = tx.query_row(
        "SELECT (SELECT generation FROM checkpoints ORDER BY seen DESC LIMIT 1)",
        [],
        |r| r.get(0),
    )?;
    if old.as_ref() == Some(&current) {
        return Ok(());
    }
    // Capture external edits at first observation, including removed IDs.
    if old.is_some() {
        tx.execute(
            "INSERT INTO revisions SELECT kind,id,?,NULL FROM revisions GROUP BY kind,id",
            [seen],
        )?;
    }
    put(&tx, seen, &s.load::<Document>()?)?;
    put(&tx, seen, &s.load::<Evidence>()?)?;
    put(&tx, seen, &s.load::<Claim>()?)?;
    checkpoint(s, &tx, seen)?;
    tx.commit()?;
    Ok(())
}
pub fn tracked<T: Record>() -> bool {
    matches!(T::FILE, Claim::FILE | Evidence::FILE | Document::FILE)
}
pub fn record(s: &Store, docs: &[Document], claims: &[Claim], evidence: &[Evidence]) -> Result<()> {
    let mut db = db(s)?;
    let tx = db.transaction()?;
    let seen = next(&tx)?;
    put(&tx, seen, docs)?;
    put(&tx, seen, claims)?;
    put(&tx, seen, evidence)?;
    checkpoint(s, &tx, seen)?;
    tx.commit()?;
    Ok(())
}
pub fn single<T: Record>(s: &Store, items: &[T]) -> Result<()> {
    let mut db = db(s)?;
    let tx = db.transaction()?;
    let seen = next(&tx)?;
    put(&tx, seen, items)?;
    checkpoint(s, &tx, seen)?;
    tx.commit()?;
    Ok(())
}
fn at<T: Record>(db: &Connection, t: Time) -> Result<IndexMap<String, T>> {
    let mut stmt = db.prepare(
        "SELECT r.id,r.body FROM revisions r JOIN
        (SELECT id,max(seen) AS seen FROM revisions WHERE kind=?1 AND seen<=?2 GROUP BY id) v
        USING(id,seen) WHERE r.kind=?1 AND r.body IS NOT NULL ORDER BY r.id",
    )?;
    let mut rows = stmt.query(params![T::FILE, t.timestamp_micros()])?;
    let mut result = IndexMap::new();
    while let Some(row) = rows.next()? {
        result.insert(
            row.get(0)?,
            serde_json::from_str(row.get_ref(1)?.as_str()?)?,
        );
    }
    Ok(result)
}
pub fn slot(c: &Claim) -> Option<String> {
    let p = normalize(c.predicate.as_deref()?).to_lowercase();
    if !matches!(
        p.as_str(),
        "status"
            | "has_status"
            | "state"
            | "capacity"
            | "unit_count"
            | "height"
            | "deadline"
            | "address"
            | "状态"
            | "容量"
            | "套数"
            | "高度"
            | "截止日期"
            | "地址"
    ) {
        return None;
    }
    let s = normalize(c.subject.as_deref()?).to_lowercase();
    if s.is_empty() || c.object.as_deref()?.trim().is_empty() {
        return None;
    }
    Some(format!("{s}\n{p}"))
}
pub fn clash(c: &Claim, d: &Claim, t: Time) -> bool {
    c.id != d.id
        && retrieval::active(d, t)
        && c.object
            .as_deref()
            .zip(d.object.as_deref())
            .is_some_and(|(a, b)| normalize(a).to_lowercase() != normalize(b).to_lowercase())
}
impl Store {
    pub fn begin_history(&self) -> Result<Time> {
        let _guard = index::write_lock(&self.0)?;
        baseline(self)?;
        Ok(Utc::now())
    }
    pub fn conflicts(&self, t: Time) -> Result<Vec<Value>> {
        let _guard = index::read_lock(&self.0)?;
        let mut groups = BTreeMap::<String, BTreeMap<String, Vec<String>>>::new();
        for c in self.load::<Claim>()? {
            if retrieval::active(&c, t)
                && let Some(key) = slot(&c)
            {
                groups
                    .entry(key)
                    .or_default()
                    .entry(normalize(c.object.as_deref().unwrap()).to_lowercase())
                    .or_default()
                    .push(c.id);
            }
        }
        Ok(groups
            .into_iter()
            .filter(|(_, v)| v.len() > 1)
            .map(|(k, v)| {
                let (s, p) = k.rsplit_once('\n').unwrap();
                json!({"subject":s,"predicate":p,"alternatives":v})
            })
            .collect())
    }
    pub fn context_at(
        &self,
        q: &str,
        k: usize,
        valid: Time,
        known: Option<Time>,
    ) -> Result<ContextBundle> {
        let _guard = index::read_lock(&self.0)?;
        let (claims, ev, docs) = if let Some(t) = known {
            ensure!(t <= Utc::now(), "Knowledge time is in the future");
            ensure!(path(self).try_exists()?, "No recorded history");
            let db = db(self)?;
            let first: Option<i64> =
                db.query_row("SELECT min(seen) FROM checkpoints", [], |r| r.get(0))?;
            ensure!(
                first.is_some_and(|a| a <= t.timestamp_micros()),
                "Requested time predates recorded history"
            );
            (
                at::<Claim>(&db, t)?,
                at::<Evidence>(&db, t)?,
                at::<Document>(&db, t)?,
            )
        } else {
            (self.by_id()?, self.by_id()?, self.by_id()?)
        };
        retrieval::snapshot_context(q, k, valid, claims.into_values().collect(), &ev, &docs)
    }
}
