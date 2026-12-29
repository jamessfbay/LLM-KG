use super::*;
use postgres::{Client, Transaction};
use postgres_native_tls::MakeTlsConnector;
pub struct Database(pub(crate) String);

const MIGRATIONS: [&str; 7] = [
    include_str!("../migrations/001_init_pgvector.sql"),
    include_str!("../migrations/002_evidence_governance.sql"),
    include_str!("../migrations/003_reasoning_ontology.sql"),
    include_str!("../migrations/004_pdf_ocr_provenance.sql"),
    include_str!("../migrations/005_decision_context_provenance.sql"),
    include_str!("../migrations/006_trace_provenance.sql"),
    include_str!("../migrations/007_hybrid.sql"),
];

impl Database {
    pub fn connect(&self) -> Result<Client> {
        let tls = MakeTlsConnector::new(native_tls::TlsConnector::new()?);
        Ok(Client::connect(&self.0, tls)?)
    }

    pub fn migrate(&self, dir: &Path) -> Result<()> {
        let mut client = self.connect()?;
        let mut tx = client.transaction()?;
        let mut scripts = vec![];
        if dir.try_exists()? {
            for entry in fs::read_dir(dir)? {
                let path = entry?.path();
                if path.extension().is_some_and(|s| s == "sql") {
                    scripts.push(path)
                }
            }
        }
        if scripts.is_empty() {
            for sql in MIGRATIONS {
                tx.batch_execute(sql)?
            }
        } else {
            let needs_trace_columns = !scripts
                .iter()
                .any(|p| p.ends_with("006_trace_provenance.sql"));
            let needs_hybrid = !scripts.iter().any(|p| p.ends_with("007_hybrid.sql"));
            scripts.sort();
            for script in scripts {
                tx.batch_execute(&fs::read_to_string(script)?)?
            }
            if needs_trace_columns {
                tx.batch_execute(MIGRATIONS[5])?;
            }
            if needs_hybrid {
                tx.batch_execute(MIGRATIONS[6])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn status(&self) -> Result<Value> {
        let mut db = self.connect()?;
        let row = db.query_one(
            "SELECT current_database()::text, current_user::text,
                    to_regclass('documents') IS NOT NULL AND to_regclass('embeddings') IS NOT NULL",
            &[],
        )?;
        let migrated: bool = row.get(2);
        let mut status = json!({"database":row.get::<_,String>(0),"user":row.get::<_,String>(1),"migrated":migrated,"documents":0,"embeddings":0});
        if migrated {
            status["pgvector"] = json!(
                db.query_opt(
                    "SELECT extversion FROM pg_extension WHERE extname='vector'",
                    &[]
                )?
                .map(|r| r.get::<_, String>(0))
            );
            for name in [
                "documents",
                "embeddings",
                "audit_events",
                "update_proposals",
                "reasoning_traces",
            ] {
                let present: bool = db
                    .query_one("SELECT to_regclass($1::text) IS NOT NULL", &[&name])?
                    .get(0);
                let n = if present {
                    db.query_one(&format!("SELECT count(*) FROM {name}"), &[])?
                        .get::<_, i64>(0)
                } else {
                    0
                };
                status[name.trim_start_matches("update_")] = json!(n);
            }
        }
        Ok(status)
    }
    pub(crate) fn get<T: Record>(&self, id: &str) -> Result<Option<T>> {
        let query = format!(
            "SELECT to_jsonb(t) - 'search_vector' FROM {} t WHERE id=$1",
            T::TABLE
        );
        Ok(self
            .connect()?
            .query_opt(&query, &[&id])?
            .map(|r| from_value(r.get(0)))
            .transpose()?)
    }
    pub(crate) fn evidence(&self, ids: &[String]) -> Result<Vec<Evidence>> {
        Ok(self
            .connect()?
            .query(
                "SELECT to_jsonb(e)-'search_vector' FROM evidence e WHERE id=ANY($1)",
                &[&ids],
            )?
            .iter()
            .map(|r| from_value(r.get(0)))
            .collect::<Result<_, _>>()?)
    }
    pub(crate) fn relations_for_claim(&self, id: &str) -> Result<Vec<Relation>> {
        Ok(self
            .connect()?
            .query(
                "SELECT to_jsonb(r) FROM relationships r WHERE claim_ids ? $1",
                &[&id],
            )?
            .iter()
            .map(|r| from_value(r.get(0)))
            .collect::<Result<_, _>>()?)
    }
    pub(crate) fn save<T: Record>(&self, item: &T) -> Result<()> {
        let mut db = self.connect()?;
        let mut tx = db.transaction()?;
        let data = json!(item);
        upsert(&mut tx, T::TABLE, &data)?;
        match T::TABLE {
            "reasoning_traces" => {
                audit(
                    &mut tx,
                    "create",
                    "reasoning_trace",
                    item.id(),
                    &Value::Null,
                    &data,
                )?;
            }
            "update_proposals" => {
                audit(
                    &mut tx,
                    "proposal",
                    string(&data["target_type"]),
                    data["target_id"].as_str().unwrap_or(item.id()),
                    &Value::Null,
                    &data,
                )?;
            }
            _ => (),
        }
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn apply<T: Record>(&self, kind: &str, item: &T, before: &Value) -> Result<String> {
        let mut db = self.connect()?;
        let mut tx = db.transaction()?;
        let data = json!(item);
        upsert(&mut tx, T::TABLE, &data)?;
        let id = audit(&mut tx, "apply", kind, item.id(), before, &data)?;
        tx.commit()?;
        Ok(id)
    }

    pub fn upsert_ingest(
        &self,
        r: &IngestResult,
        extra: &[Document],
        embeddings: &[EmbeddingRecord],
    ) -> Result<()> {
        let mut db = self.connect()?;
        let mut tx = db.transaction()?;
        let mut aliases = HashMap::new();
        for doc in std::iter::once(&r.document).chain(extra) {
            if let Some(row) =
                tx.query_opt("SELECT id FROM documents WHERE hash=$1", &[&doc.hash])?
            {
                let existing: String = row.get(0);
                if existing != doc.id {
                    aliases.insert(doc.id.clone(), existing);
                    continue;
                }
            }
            upsert(&mut tx, "documents", &json!(doc))?;
        }
        // Resolve content-addressed aliases before writing any dependent foreign keys.
        for (table, kind, rows) in [
            ("text_units", "", json!(r.text_units)),
            ("wiki_pages", "wiki_page", json!(r.wiki_pages)),
            ("evidence", "evidence", json!(r.evidence)),
            ("claims", "claim", json!(r.claims)),
            ("entities", "entity", json!(r.entities)),
            ("relationships", "relation", json!(r.relations)),
        ] {
            if let Value::Array(items) = rows {
                for mut row in items {
                    let remap = |v: &mut Value| {
                        if let Some(mapped) = aliases.get(string(v)) {
                            *v = json!(mapped)
                        }
                    };
                    for name in ["document_id", "source_id"] {
                        if let Some(v) = row.get_mut(name) {
                            remap(v)
                        }
                    }
                    if let Some(ids) = row.get_mut("source_ids").and_then(Value::as_array_mut) {
                        ids.iter_mut().for_each(remap)
                    }
                    upsert(&mut tx, table, &row)?;
                    if !kind.is_empty() {
                        audit(
                            &mut tx,
                            "create",
                            kind,
                            string(&row["id"]),
                            &Value::Null,
                            &row,
                        )?;
                    }
                }
            }
        }
        let insert = tx.prepare(
            "INSERT INTO embeddings (id,record_type,record_id,embedding,model,dimensions,text,created_at)
             VALUES ($1,$2,$3,$4::text::vector,$5,$6,$7,$8::text::timestamptz)
             ON CONFLICT (record_type,record_id) DO UPDATE SET
                 embedding=excluded.embedding, model=excluded.model,
                 dimensions=excluded.dimensions, text=excluded.text, created_at=excluded.created_at"
        )?;
        for v in embeddings {
            tx.execute(
                &insert,
                &[
                    &v.id,
                    &v.record_type,
                    &v.record_id,
                    &serde_json::to_string(&v.embedding)?,
                    &v.model,
                    &i32::try_from(v.dimensions)?,
                    &v.text,
                    &v.created_at.to_rfc3339(),
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn search(
        &self,
        q: &str,
        embedding: &[f64],
        k: usize,
        mode: &str,
    ) -> Result<(Vec<QueryHit>, Vec<Evidence>)> {
        self.search_model(q, embedding, k, mode, None)
    }

    pub(crate) fn search_model(
        &self,
        q: &str,
        embedding: &[f64],
        k: usize,
        mode: &str,
        model: Option<&str>,
    ) -> Result<(Vec<QueryHit>, Vec<Evidence>)> {
        ensure!(matches!(mode, "basic" | "local"), "Unsupported query mode");
        if k == 0 || tokens(q).is_empty() {
            return Ok((vec![], vec![]));
        }
        let mut db = self.connect()?;
        let vector = serde_json::to_string(embedding)?;
        let n = i64::try_from(k.saturating_mul(4).max(32))?;
        let primary = if mode == "basic" {
            "text_unit"
        } else {
            "entity"
        };
        let kinds = vec![primary, "claim", "evidence"];
        // Only constant, allowlisted table and column identifiers enter SQL.
        let mut lexical = vec![];
        let mut candidates = HashMap::new();
        for (kind, table, col) in [
            (
                primary,
                if primary == "entity" {
                    "entities"
                } else {
                    "text_units"
                },
                if primary == "entity" { "name" } else { "text" },
            ),
            ("claim", "claims", "text"),
            ("evidence", "evidence", "quote"),
        ] {
            let sql = format!(
                "SELECT id,ts_rank(search_vector,plainto_tsquery('english',$1))::float8
                FROM {table} WHERE search_vector @@ plainto_tsquery('english',$1)
                OR {col} ILIKE '%'||$2||'%' ESCAPE '!' ORDER BY 2 DESC,id LIMIT $3"
            );
            let literal = q.replace('!', "!!").replace('%', "!%").replace('_', "!_");
            for r in db.query(&sql, &[&q, &literal, &n])? {
                lexical.push((kind.to_owned(), r.get::<_, String>(0), r.get::<_, f64>(1)));
            }
        }
        lexical.sort_by(|a, b| b.2.total_cmp(&a.2));
        lexical.truncate(n as usize);
        // A plain ascending distance operator with LIMIT is required for HNSW.
        // Keep the distance filter outside the materialized nearest list.
        let rows=db.query("WITH nearest AS MATERIALIZED (
             SELECT record_type,record_id,embedding <=> $1::text::vector AS distance
             FROM embeddings WHERE record_type=ANY($2) AND ($4::text IS NULL OR model=$4)
             ORDER BY embedding <=> $1::text::vector LIMIT $3)
             SELECT record_type,record_id FROM nearest WHERE distance<1 ORDER BY distance,record_type,record_id",
             &[&vector,&kinds,&n,&model])?;
        let dense: Vec<_> = rows
            .iter()
            .map(|r| (r.get::<_, String>(0), r.get::<_, String>(1), 0.))
            .collect();
        let mut entities = vec![];
        let mut ids = HashMap::<String, BTreeSet<String>>::new();
        for (ty, id, _) in lexical.iter().chain(&dense) {
            ids.entry(ty.clone()).or_default().insert(id.clone());
        }
        for (ty, keys) in ids {
            let table = match ty.as_str() {
                "entity" => "entities",
                "claim" => "claims",
                "evidence" => "evidence",
                "text_unit" => "text_units",
                _ => continue,
            };
            for row in db.query(
                &format!("SELECT to_jsonb(t)-'search_vector' FROM {table} t WHERE id=ANY($1)"),
                &[&keys.into_iter().collect::<Vec<_>>()],
            )? {
                let v: Value = row.get(0);
                let h = match ty.as_str() {
                    "claim" => QueryHit::from_claim(&from_value(v)?),
                    "evidence" => QueryHit::from_evidence(&from_value(v)?),
                    "entity" => {
                        let e: Entity = from_value(v)?;
                        let mut hit = QueryHit::hit(
                            "entity",
                            &e.id,
                            &format!(
                                "{} ({}): {}",
                                e.name,
                                e.entity_type,
                                e.description.unwrap_or_default()
                            ),
                            0.,
                            vec![],
                        );
                        hit.title = Some(e.name);
                        hit
                    }
                    _ => QueryHit::hit(
                        "text_unit",
                        string(&v["id"]),
                        string(&v["text"]),
                        0.,
                        vec![],
                    ),
                };
                candidates.insert((ty.clone(), h.id.clone()), h);
            }
        }
        let mut lists = vec![];
        for ranked in [lexical, dense] {
            let list: Vec<_> = ranked
                .into_iter()
                .filter_map(|(ty, id, _)| candidates.get(&(ty, id)).cloned())
                .collect();
            entities.extend(
                list.iter()
                    .filter(|h| h.kind == "entity")
                    .map(|h| h.id.clone())
                    .take(k),
            );
            lists.push(list);
        }
        if !entities.is_empty() {
            let mut graph = vec![];
            let mut seen = HashSet::new();
            let mut claims = BTreeSet::new();
            let mut refs = BTreeSet::new();
            for _ in 0..retrieval::depth(q) {
                let mut next = vec![];
                for r in db.query("SELECT r.id,s.name,r.predicate,o.name,r.claim_ids,r.evidence_ids,r.confidence,r.subject_id,r.object_id
                  FROM relationships r JOIN entities s ON s.id=r.subject_id JOIN entities o ON o.id=r.object_id
                  WHERE (r.subject_id=ANY($1) OR r.object_id=ANY($1))
                  AND r.review_state IN ('approved','auto_accepted')
                  AND s.review_state IN ('approved','auto_accepted') AND o.review_state IN ('approved','auto_accepted')
                  AND (r.valid_from IS NULL OR r.valid_from<=now()) AND (r.valid_to IS NULL OR r.valid_to>now())
                  AND EXISTS (
                    SELECT 1 FROM jsonb_array_elements_text(r.evidence_ids) eid
                    JOIN evidence e ON e.id=eid
                    JOIN documents d ON d.id=e.source_id
                    WHERE e.review_state IN ('approved','auto_accepted') AND e.version>0
                    AND d.hash<>'' AND d.hash=e.source_content_hash AND btrim(e.quote)<>''
                    AND substring(d.content FROM e.quote_start+1 FOR e.quote_end-e.quote_start)=e.quote
                    AND (r.claim_ids='[]'::jsonb OR EXISTS (
                      SELECT 1 FROM jsonb_array_elements_text(r.claim_ids) cid JOIN claims c ON c.id=cid
                      WHERE c.status='active' AND c.review_state IN ('approved','auto_accepted')
                      AND c.evidence_ids ? e.id AND c.source_ids ? d.id AND c.conflicts_with='[]'::jsonb
                      AND (c.valid_from IS NULL OR c.valid_from<=now()) AND (c.valid_to IS NULL OR c.valid_to>now())
                    ))
                  )
                  ORDER BY r.confidence DESC,r.id LIMIT $2",&[&entities,&n])?{
                    let id:String=r.get(0);
                    if !seen.insert(id.clone()){continue}
                    next.extend([r.get::<_,String>(7),r.get::<_,String>(8)]);
                    claims.extend(strings(&r.get(4)));
                    let evidence=strings(&r.get(5));
                    refs.extend(evidence.iter().cloned());
                    graph.push(QueryHit::hit("relation",&id,&format!("{} -> {} -> {}",r.get::<_,&str>(1),r.get::<_,&str>(2),r.get::<_,&str>(3)),r.get(6),evidence));
                }
                if next.is_empty() {
                    break;
                }
                entities = next;
            }
            for row in db.query("SELECT to_jsonb(c)-'search_vector' FROM claims c WHERE id=ANY($1) ORDER BY confidence DESC,id LIMIT $2",&[&claims.into_iter().collect::<Vec<_>>(),&n])?{
                let c:Claim=from_value(row.get(0))?;
                graph.push(QueryHit::from_claim(&c));refs.extend(c.evidence_ids);
            }
            for row in db.query("SELECT to_jsonb(e)-'search_vector' FROM evidence e WHERE id=ANY($1) ORDER BY confidence DESC,id LIMIT $2",&[&refs.into_iter().collect::<Vec<_>>(),&n])?{
                graph.push(QueryHit::from_evidence(&from_value(row.get(0))?));
            }
            lists.push(graph);
        }
        let hits = retrieval::fuse(lists, k);
        let refs: Vec<_> = hits
            .iter()
            .flat_map(|h| h.evidence_ids.iter().cloned())
            .collect();
        let evidence = db
            .query(
                "SELECT to_jsonb(e)-'search_vector' FROM evidence e WHERE id=ANY($1) ORDER BY id",
                &[&refs],
            )?
            .into_iter()
            .map(|r| from_value(r.get(0)))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((hits, evidence))
    }
    /// Each batch commits independently so interrupted backfills can resume.
    pub fn backfill(&self, s: &Settings) -> Result<usize> {
        let mut db = self.connect()?;
        let mut count = 0;
        for (ty, table, field) in [
            ("claim", "claims", "text"),
            ("evidence", "evidence", "quote"),
        ] {
            let mut after = String::new();
            loop {
                let sql=format!("SELECT t.id,t.{field} FROM {table} t LEFT JOIN embeddings em ON em.record_type=$1 AND em.record_id=t.id
                  WHERE t.id>$2 AND (em.id IS NULL OR em.model<>$3 OR em.text<>t.{field}) ORDER BY t.id LIMIT 64");
                let batch = db.query(&sql, &[&ty, &after, &s.embedding_model])?;
                if batch.is_empty() {
                    break;
                }
                let texts: Vec<&str> = batch.iter().map(|r| r.get(1)).collect();
                let vectors = s.embed_texts(&texts)?;
                let mut tx = db.transaction()?;
                for (row, vector) in batch.iter().zip(vectors) {
                    after = row.get(0);
                    let text: &str = row.get(1);
                    // Skip any source that changed while the embedding request was running.
                    count+=tx.execute(&format!("INSERT INTO embeddings(id,record_type,record_id,embedding,model,dimensions,text,created_at)
                     SELECT $1,$2,$3,$4::text::vector,$5,$6,$7,now() FROM {table} WHERE id=$3 AND {field}=$7
                     ON CONFLICT(record_type,record_id) DO UPDATE SET embedding=excluded.embedding,model=excluded.model,dimensions=excluded.dimensions,text=excluded.text,created_at=now()"),
                     &[&stable_id("emb",&format!("{ty}:{after}:{}",s.embedding_model)),&ty,&after,&serde_json::to_string(&vector)?,&s.embedding_model,&i32::try_from(s.embedding_dimensions)?,&text])? as usize;
                }
                tx.commit()?;
            }
        }
        Ok(count)
    }
}

// Table names come from sealed record types. Only top-level struct fields become
// identifiers. All record data, including arbitrary metadata, is bound as JSONB.
fn upsert(tx: &mut Transaction, table: &str, row: &Value) -> Result<()> {
    let mut data = row.clone();
    let obj = data.as_object_mut().context("Expected a record")?;
    if table == "audit_events" {
        for key in ["before", "after"] {
            let value = obj.remove(key).unwrap_or_default();
            obj.insert(format!("{key}_payload"), value);
        }
    }
    let mut cols = vec![];
    let mut changes = vec![];
    for key in obj.keys() {
        ensure!(
            key.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
            "Invalid field"
        );
        cols.push(format!("\"{key}\""));
        if key != "id" {
            changes.push(format!("\"{key}\"=excluded.\"{key}\""))
        }
    }
    let columns = cols.join(",");
    let conflict = if table == "audit_events" {
        "NOTHING".into()
    } else {
        format!("UPDATE SET {}", changes.join(","))
    };
    let sql = format!(
        "INSERT INTO {table} ({columns}) SELECT {columns} FROM jsonb_populate_record(NULL::{table}, $1::jsonb) ON CONFLICT (id) DO {conflict}"
    );
    tx.execute(&sql, &[&data])
        .with_context(|| format!("Unable to write {table}"))?;
    Ok(())
}

fn audit(
    tx: &mut Transaction,
    ty: &str,
    kind: &str,
    id: &str,
    before: &Value,
    after: &Value,
) -> Result<String> {
    let event = stable_id("audit", &json!([ty, kind, id, after]).to_string());
    upsert(
        tx,
        "audit_events",
        &json!({
            "id": event,
            "event_type": ty,
            "target_type": kind,
            "target_id": id,
            "before": before,
            "after": after,
            "actor": "system",
            "source": "llm-kg",
            "created_at": Utc::now()
        }),
    )?;
    Ok(event)
}
