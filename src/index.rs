//! A derived index. JSONL and Markdown remain authoritative.
use super::*;
use rusqlite::{Connection, OptionalExtension, params};
use std::fs::File;

const CACHE: &str = ".llm_kg/search-v2.sqlite3";
const KINDS: [&str; 6] = [
    "claim", "evidence", "document", "wiki", "entity", "relation",
];
fn kind(file: &str) -> Option<&'static str> {
    match file {
        Claim::FILE => Some("claim"),
        Evidence::FILE => Some("evidence"),
        Document::FILE => Some("document"),
        Entity::FILE => Some("entity"),
        Relation::FILE => Some("relation"),
        _ => None,
    }
}
fn stamp(path: &Path) -> Result<String> {
    let m = match path.metadata() {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(e) => return Err(e.into()),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(format!(
            "{}:{}:{}:{}:{}:{}:{}",
            m.dev(),
            m.ino(),
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec()
        ))
    }
    #[cfg(not(unix))]
    Ok(format!("{:?}:{}", m.modified()?, m.len()))
}
pub fn generation(root: &Path) -> Result<[String; 3]> {
    let dir = root.join("graph_store");
    Ok([
        stamp(&dir.join(Claim::FILE))?,
        stamp(&dir.join(Evidence::FILE))?,
        stamp(&dir.join(Document::FILE))?,
    ])
}
fn fingerprint(store: &Store, ty: &str) -> Result<String> {
    if ty == "wiki" {
        let dir = store.0.join("wiki");
        let mut state = BTreeMap::new();
        if dir.try_exists()? {
            for entry in walkdir::WalkDir::new(dir) {
                let entry = entry?;
                if entry.file_type().is_file()
                    && entry.path().extension().is_some_and(|x| x == "md")
                    && !matches!(entry.file_name().to_str(), Some("log.md" | "index.md"))
                {
                    state.insert(entry.path().to_path_buf(), stamp(entry.path())?);
                }
            }
        }
        return Ok(sha256(serde_json::to_vec(&state)?));
    }
    let file = storage::FILES
        .iter()
        .find(|f| kind(f) == Some(ty))
        .context("Unknown index")?;
    let version = stamp(&store.0.join("graph_store").join(file))?;
    Ok(if ty == "claim" {
        format!("slots-1:{version}")
    } else if ty == "document" {
        format!("layout-2:{version}")
    } else {
        version
    })
}
pub fn read_lock(root: &Path) -> Result<File> {
    let dir = root.join(".llm_kg");
    fs::create_dir_all(&dir)?;
    let file = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(dir.join("graph.lock"))?;
    file.lock_shared()?;
    Ok(file)
}
pub fn write_lock(root: &Path) -> Result<File> {
    storage::lock(&root.join(".llm_kg/graph.lock"), true)
}

fn open(store: &Store) -> Result<Connection> {
    let path = store.0.join(CACHE);
    let _init = storage::lock(&path.with_extension("init.lock"), true)?;
    let db = Connection::open(&path)?;
    db.busy_timeout(std::time::Duration::from_secs(90))?;
    ledger::enable_wal(&db)?;
    db.execute_batch("PRAGMA synchronous=NORMAL; PRAGMA cache_size=-131072;
    CREATE TABLE IF NOT EXISTS generation(kind TEXT PRIMARY KEY,stamp TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS records(seq INTEGER PRIMARY KEY,kind TEXT NOT NULL,id TEXT NOT NULL,body TEXT NOT NULL,len INTEGER,UNIQUE(kind,id));
    CREATE INDEX IF NOT EXISTS by_source ON records(json_extract(body,'$.source_id')) WHERE kind='evidence';
    CREATE TABLE IF NOT EXISTS slots(slot TEXT,seq INTEGER PRIMARY KEY);
    CREATE INDEX IF NOT EXISTS slots_by_name ON slots(slot);
    CREATE INDEX IF NOT EXISTS by_key ON records(seq,id);
    CREATE INDEX IF NOT EXISTS lengths ON records(kind,len);
    CREATE TABLE IF NOT EXISTS posting(term TEXT,seq INTEGER,kind TEXT,tf INTEGER,len INTEGER,ctx INTEGER,PRIMARY KEY(term,seq)) WITHOUT ROWID;
    CREATE INDEX IF NOT EXISTS by_row ON posting(seq);
    CREATE TABLE IF NOT EXISTS adjacency(node TEXT,seq INTEGER,PRIMARY KEY(node,seq)) WITHOUT ROWID;
    CREATE INDEX IF NOT EXISTS by_edge ON adjacency(seq);")?;
    Ok(db)
}
fn current(db: &Connection, ty: &str, ver: &str) -> Result<bool> {
    Ok(db
        .query_row("SELECT stamp FROM generation WHERE kind=?", [ty], |r| {
            r.get::<_, String>(0)
        })
        .optional()?
        .as_deref()
        == Some(ver))
}
fn mark(db: &Connection, ty: &str, ver: &str) -> Result<()> {
    db.execute("INSERT OR REPLACE INTO generation VALUES(?,?)", [ty, ver])?;
    Ok(())
}
fn remove(db: &Connection, seq: i64) -> Result<()> {
    db.prepare_cached("DELETE FROM slots WHERE seq=?")?
        .execute([seq])?;
    db.prepare_cached("DELETE FROM posting WHERE seq=?")?
        .execute([seq])?;
    db.prepare_cached("DELETE FROM adjacency WHERE seq=?")?
        .execute([seq])?;
    Ok(())
}
fn put(db: &Connection, ty: &str, key: &str, v: Value) -> Result<()> {
    let body = serde_json::to_string(&v)?;
    let old = db
        .prepare_cached("SELECT seq,body=?3 FROM records WHERE kind=?1 AND id=?2")?
        .query_row([ty, key, &body], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?))
        })
        .optional()?;
    if let Some((seq, same)) = old {
        if same {
            return Ok(());
        }
        remove(db, seq)?;
    }
    let text = match ty {
        "wiki" => string(&v["content_md"]),
        "claim" | "unit" => string(&v["text"]),
        "evidence" => string(&v["quote"]),
        "entity" => string(&v["name"]),
        _ => "",
    };
    let words = index_tokens(text);
    let len = words.len() as i64;
    let seq: i64 = db
        .prepare_cached(
            "INSERT INTO records(kind,id,body,len) VALUES(?,?,?,?)
        ON CONFLICT(kind,id) DO UPDATE SET body=excluded.body,len=excluded.len RETURNING seq",
        )?
        .query_row(params![ty, key, body, len], |r| r.get(0))?;
    let mut freq = HashMap::<String, i64>::new();
    for word in words {
        *freq.entry(word).or_default() += 1;
    }
    if ty == "claim" {
        if !v["predicate"].is_null()
            && let Some(key) = timeline::slot(&from_value(v.clone())?)
        {
            db.prepare_cached("INSERT INTO slots VALUES(?,?)")?
                .execute(params![key, seq])?;
        }
        for field in ["subject", "predicate", "object"] {
            for w in index_tokens(string(&v[field])) {
                freq.entry(w).or_default();
            }
        }
    }
    let mut stmt = db.prepare_cached("INSERT INTO posting VALUES(?,?,?,?,?,?)")?;
    for (term, tf) in freq {
        stmt.execute(params![term, seq, ty, tf, len, ty == "claim"])?;
    }
    if ty == "relation" {
        for endpoint in ["subject_id", "object_id"] {
            db.prepare_cached("INSERT OR IGNORE INTO adjacency VALUES(?,?)")?
                .execute(params![string(&v[endpoint]), seq])?;
        }
    }
    if ty == "document" {
        if old.is_none()
            && v["source_type"] != "pdf"
            && v["metadata"]["table_cells"].is_null()
            && v["metadata"]["ocr_regions"].is_null()
        {
            return Ok(());
        }
        let d: Document = from_value(v)?;
        // Derived page units are owned by this document, including when re-OCR changes page counts.
        let mut stmt = db.prepare_cached(
            "SELECT seq FROM records WHERE kind='unit' AND json_extract(body,'$.source_id')=?",
        )?;
        let old = stmt
            .query_map([key], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in old {
            remove(db, id)?;
            db.execute("DELETE FROM records WHERE seq=?", [id])?;
        }
        for (page, h) in layout::units(&d) {
            let mut data = json!(h);
            data["page"] = json!(page);
            data["source_id"] = json!(key);
            put(db, "unit", &h.id, data)?;
        }
    }
    Ok(())
}
fn insert<T: Record>(db: &Connection, ty: &str, items: &[T]) -> Result<()> {
    for row in items {
        put(db, ty, row.id(), serde_json::to_value(row)?)?;
    }
    Ok(())
}
// Called under the per-file writer lock. Interruption leaves an old stamp,
// so the next reader will rebuild the affected table from the source.
pub fn delta<T: Record>(s: &Store, items: &[T], old: &str) -> Result<()> {
    if let Some(ty) = kind(T::FILE)
        && s.0.join(CACHE).try_exists()?
    {
        let mut db = open(s)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if current(&tx, ty, old)? {
            insert(&tx, ty, items)?;
            mark(&tx, ty, &fingerprint(s, ty)?)?;
            tx.commit()?;
        }
    }
    Ok(())
}
pub fn before<T: Record>(s: &Store) -> Result<String> {
    if let Some(ty) = kind(T::FILE) {
        return fingerprint(s, ty);
    }
    Ok(String::new())
}
fn rebuild(db: &Connection, store: &Store, ty: &str) -> Result<()> {
    for name in [ty, "unit"]
        .into_iter()
        .take(if ty == "document" { 2 } else { 1 })
    {
        db.execute(
            "DELETE FROM posting WHERE seq IN (SELECT seq FROM records WHERE kind=?)",
            [name],
        )?;
        db.execute("DELETE FROM records WHERE kind=?", [name])?;
    }
    match ty {
        "claim" => {
            db.execute("DELETE FROM slots", [])?;
            insert(db, ty, &store.load::<Claim>()?)?;
        }
        "evidence" => insert(db, ty, &store.load::<Evidence>()?)?,
        "document" => insert(db, ty, &store.load::<Document>()?)?,
        "entity" => insert(db, ty, &store.load::<Entity>()?)?,
        "relation" => {
            db.execute("DELETE FROM adjacency", [])?;
            insert(db, ty, &store.load::<Relation>()?)?;
        }
        "wiki" => {
            for p in store.pages()? {
                put(db, ty, &p.path, json!(p))?;
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}
pub struct Search {
    db: Connection,
    _guard: File,
}
impl Store {
    pub fn refresh_index(&self) -> Result<()> {
        Search::new(self, true)?;
        Ok(())
    }
}
impl Search {
    pub fn new(s: &Store, all: bool) -> Result<Self> {
        let guard = read_lock(&s.0)?;
        let mut db = open(s)?;
        let mut stale = vec![];
        for ty in &KINDS[..if all { 6 } else { 3 }] {
            let ver = fingerprint(s, ty)?;
            if !current(&db, ty, &ver)? {
                stale.push((*ty, ver));
            }
        }
        if !stale.is_empty() {
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            for (ty, ver) in stale {
                if current(&tx, ty, &ver)? {
                    continue;
                }
                rebuild(&tx, s, ty)?;
                ensure!(fingerprint(s, ty)? == ver, "Source changed while indexing");
                mark(&tx, ty, &ver)?;
            }
            tx.commit()?;
        }
        db.execute_batch("BEGIN")?;
        Ok(Self { db, _guard: guard })
    }
    pub fn get<T: serde::de::DeserializeOwned>(&self, ty: &str, id: &str) -> Result<Option<T>> {
        let value = self
            .db
            .prepare_cached("SELECT body FROM records WHERE kind=? AND id=?")?
            .query_row([ty, id], |r| r.get::<_, String>(0))
            .optional()?;
        Ok(value.map(|v| serde_json::from_str(&v)).transpose()?)
    }
    pub fn candidate(&self, id: &str, t: chrono::DateTime<Utc>) -> Result<Claim> {
        let mut c: Claim = self.get("claim", id)?.context("Missing indexed claim")?;
        if let Some(key) = timeline::slot(&c) {
            let mut stmt = self
                .db
                .prepare_cached("SELECT body FROM slots JOIN records USING(seq) WHERE slot=?")?;
            let mut rows = stmt.query([key])?;
            while let Some(row) = rows.next()? {
                let d: Claim = serde_json::from_str(row.get_ref(0)?.as_str()?)?;
                if timeline::clash(&c, &d, t) {
                    c.conflicts_with.push(d.id)
                }
            }
        }
        Ok(c)
    }
    pub fn ranked(&self, query: &HashSet<String>) -> Result<Vec<String>> {
        let mut scores = HashMap::<String, i64>::new();
        let mut stmt=self.db.prepare("SELECT r.id FROM posting p JOIN records r INDEXED BY by_key USING(seq) WHERE p.term=? AND p.ctx=1")?;
        for word in query {
            for id in stmt.query_map([word], |r| r.get::<_, String>(0))? {
                *scores.entry(id?).or_default() += 1;
            }
        }
        let mut rows: Vec<_> = scores.into_iter().collect();
        rows.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        Ok(rows.into_iter().map(|r| r.0).collect())
    }
}

fn snippet(text: &str, query: &[String]) -> String {
    let lower = text.to_lowercase();
    let pos = query
        .iter()
        .filter_map(|t| lower.find(t))
        .min()
        .unwrap_or(0);
    let start = lower[..pos].chars().count().saturating_sub(80);
    normalize(&text.chars().skip(start).take(360).collect::<String>())
}
impl Search {
    fn hit(&self, seq: i64) -> Result<QueryHit> {
        let (kind, body): (String, String) = self
            .db
            .prepare_cached("SELECT kind,body FROM records WHERE seq=?")?
            .query_row([seq], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(match kind.as_str() {
            "wiki" => {
                let w: WikiPage = serde_json::from_str(&body)?;
                let mut hit = QueryHit::hit("wiki", &w.id, &w.content_md, 0., vec![]);
                hit.title = Some(w.title);
                hit.path = Some(w.path);
                hit
            }
            "claim" => QueryHit::from_claim(&serde_json::from_str(&body)?),
            "evidence" => QueryHit::from_evidence(&serde_json::from_str(&body)?),
            "unit" => {
                let meta: Value = serde_json::from_str(&body)?;
                let page = meta["page"].as_u64().context("Missing page")?;
                let source = string(&meta["source_id"]);
                let doc: Document = self
                    .get("document", source)?
                    .context("Missing page source")?;
                let mut hit: QueryHit = serde_json::from_str(&body)?;
                let mut stmt=self.db.prepare_cached("SELECT body FROM records WHERE kind='evidence' AND json_extract(body,'$.source_id')=? ORDER BY seq")?;
                let mut rows = stmt.query([source])?;
                while let Some(row) = rows.next()? {
                    let e: Evidence = serde_json::from_str(row.get_ref(0)?.as_str()?)?;
                    if e.page_number.unwrap_or(1) as u64 == page
                        && (hit.text.contains(&e.quote) || e.quote.contains(&hit.text))
                        && retrieval::bound(&e, &doc)
                    {
                        hit.evidence_ids.push(e.id)
                    }
                }
                hit
            }
            _ => bail!("Unexpected search record"),
        })
    }
    fn lexical(&self, words: &[String], k: usize, bm25: bool) -> Result<Vec<QueryHit>> {
        let (n,mean):(f64,f64)=self.db.query_row("SELECT COUNT(*),coalesce(avg(len),1) FROM records WHERE kind IN ('wiki','unit','claim','evidence')",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
        let mut scores = HashMap::<i64, (i32, f64)>::new();
        let mut stmt = self.db.prepare(
            "SELECT seq,kind,tf,len FROM posting WHERE term=? AND tf>0 AND kind!='entity'",
        )?;
        for word in words {
            let mut rows = stmt.query([word])?;
            let mut found = vec![];
            while let Some(row) = rows.next()? {
                let order = match row.get_ref(1)?.as_str()? {
                    "wiki" => 0,
                    "claim" => 1,
                    "evidence" => 2,
                    _ => 3,
                };
                found.push((
                    row.get::<_, i64>(0)?,
                    order,
                    row.get::<_, f64>(2)?,
                    row.get::<_, f64>(3)?,
                ));
            }
            let df = found.len() as f64;
            for (seq, order, tf, len) in found {
                let value = if bm25 {
                    ((n + 1.) / (df + 0.5)).ln() * tf * 2.2
                        / (tf + 1.2 * (0.25 + 0.75 * len / mean.max(1.)))
                } else {
                    tf * (((1. + n) / (1. + df)).ln() + 1.) / len.max(1.).sqrt()
                };
                scores.entry(seq).or_insert((order, 0.)).1 += value;
            }
        }
        let mut ranked: Vec<_> = scores
            .into_iter()
            .map(|(seq, (order, n))| (seq, order, round4(n)))
            .filter(|x| x.2 > 0.)
            .collect();
        let cmp = |a: &(i64, i32, f64), b: &(i64, i32, f64)| {
            b.2.total_cmp(&a.2).then(a.1.cmp(&b.1)).then(a.0.cmp(&b.0))
        };
        if ranked.len() > k {
            ranked.select_nth_unstable_by(k, cmp);
            ranked.truncate(k);
        }
        ranked.sort_unstable_by(cmp);
        ranked
            .into_iter()
            .map(|(seq, _, score)| {
                let mut h = self.hit(seq)?;
                h.score = score;
                h.text = snippet(&h.text, words);
                Ok(h)
            })
            .collect()
    }
    // Limit breadth and depth. Only walk recorded, current relations.
    fn expand(&self, words: &[String], limit: usize, depth: usize) -> Result<Vec<QueryHit>> {
        let mut seeds = BTreeMap::<String, usize>::new();
        let mut stmt=self.db.prepare("SELECT r.id FROM posting p JOIN records r USING(seq) WHERE p.kind='entity' AND p.term=? ORDER BY r.id LIMIT 64")?;
        for word in words {
            for id in stmt.query_map([word], |r| r.get::<_, String>(0))? {
                *seeds.entry(id?).or_default() += 1;
            }
        }
        let mut starts: Vec<_> = seeds.into_iter().collect();
        starts.sort_by_key(|s| std::cmp::Reverse(s.1));
        let mut frontier: Vec<_> = starts.into_iter().take(8).map(|x| x.0).collect();
        let mut seen = HashSet::new();
        let mut edges = HashSet::new();
        let mut hits = vec![];
        let now = Utc::now();
        let mut adj = self.db.prepare(
            "SELECT body FROM adjacency JOIN records USING(seq) WHERE node=? ORDER BY seq LIMIT 32",
        )?;
        for hop in 0..depth {
            for id in std::mem::take(&mut frontier) {
                if !seen.insert(id.clone()) {
                    continue;
                }
                let mut rows = adj.query([&id])?;
                while let Some(row) = rows.next()? {
                    let r: Relation = serde_json::from_str(row.get_ref(0)?.as_str()?)?;
                    if !edges.insert(r.id.clone())
                        || !retrieval::accepted(&r.governance)
                        || r.valid_from.is_some_and(|x| x > now)
                        || r.valid_to.is_some_and(|x| x <= now)
                    {
                        continue;
                    }
                    let (Some(a), Some(b)) = (
                        self.get::<Entity>("entity", &r.subject_id)?,
                        self.get::<Entity>("entity", &r.object_id)?,
                    ) else {
                        continue;
                    };
                    if !retrieval::accepted(&a.governance) || !retrieval::accepted(&b.governance) {
                        continue;
                    }
                    let mut refs = if r.claim_ids.is_empty() {
                        r.evidence_ids.clone()
                    } else {
                        vec![]
                    };
                    for cid in &r.claim_ids {
                        if let Some(c) = self.get::<Claim>("claim", cid)?
                            && retrieval::active(&c, now)
                        {
                            for id in c.evidence_ids {
                                if let Some(e) = self.get::<Evidence>("evidence", &id)?
                                    && c.source_ids.contains(&e.source_id)
                                {
                                    refs.push(id)
                                }
                            }
                        }
                    }
                    let mut verified = vec![];
                    for eid in refs.into_iter().collect::<BTreeSet<_>>() {
                        if let Some(e) = self.get::<Evidence>("evidence", &eid)?
                            && let Some(d) = self.get::<Document>("document", &e.source_id)?
                            && retrieval::bound(&e, &d)
                        {
                            verified.push(eid);
                        }
                    }
                    if verified.is_empty() {
                        continue;
                    }
                    hits.push(QueryHit::hit(
                        "relation",
                        &r.id,
                        &format!("{} -> {} -> {}", a.name, r.predicate, b.name),
                        r.confidence / (hop + 1) as f64,
                        verified,
                    ));
                    frontier.push(if id == a.id { b.id } else { a.id });
                    if hits.len() >= limit {
                        return Ok(hits);
                    }
                }
            }
            if frontier.is_empty() {
                break;
            }
        }
        Ok(hits)
    }
}
pub fn local(
    store: Store,
    q: &str,
    k: usize,
    mode: &str,
) -> Result<(Vec<QueryHit>, Vec<Evidence>)> {
    let words = tokens(q);
    if words.is_empty() || k == 0 {
        return Ok((vec![], vec![]));
    }
    let search = Search::new(&store, true)?;
    let depth = retrieval::depth(q);
    let graph = mode == "local" && depth > 1;
    let mut hits = search.lexical(&words, k, mode == "basic" || graph)?;
    if graph {
        let extra = search.expand(&words, k.min(64), depth)?;
        if !extra.is_empty() {
            hits = retrieval::fuse(vec![hits, extra], k);
        }
    }
    let mut cited = vec![];
    for id in hits
        .iter()
        .flat_map(|h| &h.evidence_ids)
        .collect::<BTreeSet<_>>()
    {
        if let Some(e) = search.get("evidence", id)? {
            cited.push(e);
        }
    }
    Ok((hits, cited))
}
