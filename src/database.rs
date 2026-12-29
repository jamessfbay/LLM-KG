use super::*;
use postgres::{Client, Transaction};
use postgres_native_tls::MakeTlsConnector;
pub struct Database(pub(crate) String);

const MIGRATIONS: [&str; 6] = [
    include_str!("../migrations/001_init_pgvector.sql"),
    include_str!("../migrations/002_evidence_governance.sql"),
    include_str!("../migrations/003_reasoning_ontology.sql"),
    include_str!("../migrations/004_pdf_ocr_provenance.sql"),
    include_str!("../migrations/005_decision_context_provenance.sql"),
    include_str!("../migrations/006_trace_provenance.sql"),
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
            scripts.sort();
            for script in scripts {
                tx.batch_execute(&fs::read_to_string(script)?)?
            }
            if needs_trace_columns {
                tx.batch_execute(MIGRATIONS[5])?;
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
        let mut db = self.connect()?;
        let k = i64::try_from(k)?;
        let vector = serde_json::to_string(embedding)?;
        let mut hits = vec![];
        let mut evidence = vec![];
        if mode == "basic" {
            const SEARCH_TEXT: &str = "
    SELECT t.id, t.text,
           1-(em.embedding <=> $1::text::vector)+ts_rank(t.search_vector, plainto_tsquery('english', $2)) AS score
    FROM text_units t
    JOIN embeddings em ON em.record_type='text_unit' AND em.record_id=t.id
    WHERE t.search_vector @@ plainto_tsquery('english', $2)
        OR em.embedding <=> $1::text::vector < 1
    ORDER BY score DESC
    LIMIT $3";
            for row in db.query(SEARCH_TEXT, &[&vector, &q, &k])? {
                hits.push(QueryHit::hit(
                    "text_unit",
                    row.get(0),
                    row.get(1),
                    round4(row.get(2)),
                    vec![],
                ));
            }
            return Ok((hits, evidence));
        }
        ensure!(mode == "local", "Unsupported query mode");
        let mut entities: Vec<String> = vec![];
        const SEARCH_ENTITIES: &str = "
    SELECT e.id, e.name, e.entity_type, coalesce(e.description, ''),
           coalesce(1-(em.embedding <=> $1::text::vector), 0)
           + ts_rank(e.search_vector, plainto_tsquery('english', $2)) AS score
    FROM entities e
    LEFT JOIN embeddings em ON em.record_type='entity' AND em.record_id=e.id
    WHERE e.search_vector @@ plainto_tsquery('english', $2)
        OR e.name ILIKE ('%' || $2 || '%')
        OR em.embedding <=> $1::text::vector < 1
    ORDER BY score DESC
    LIMIT $3";
        for row in db.query(SEARCH_ENTITIES, &[&vector, &q, &k])? {
            entities.push(row.get(0));
            let text = format!(
                "{} ({}): {}",
                row.get::<_, &str>(1),
                row.get::<_, &str>(2),
                row.get::<_, &str>(3)
            );
            let mut hit = QueryHit::hit("entity", row.get(0), &text, round4(row.get(4)), vec![]);
            hit.title = Some(row.get(1));
            hits.push(hit)
        }
        let mut claims = vec![];
        let mut ids = vec![];
        const RELATED_EDGES: &str = "
    SELECT r.id, s.name, r.predicate, o.name, r.claim_ids, r.evidence_ids, r.confidence
    FROM relationships r
    JOIN entities s ON s.id=r.subject_id
    JOIN entities o ON o.id=r.object_id
    WHERE r.subject_id=ANY($1)
        OR r.object_id=ANY($1)
    ORDER BY r.confidence DESC
    LIMIT $2";
        for row in db.query(RELATED_EDGES, &[&entities, &k.saturating_mul(2)])? {
            claims.extend(strings(&row.get(4)));
            let refs = strings(&row.get(5));
            ids.extend(refs.clone());
            let text = format!(
                "{} -> {} -> {}",
                row.get::<_, &str>(1),
                row.get::<_, &str>(2),
                row.get::<_, &str>(3)
            );
            let mut hit = QueryHit::hit("relation", row.get(0), &text, row.get(6), refs);
            hit.title = Some(row.get(2));
            hits.push(hit)
        }
        const RELATED_CLAIMS: &str = "
    SELECT to_jsonb(c)-'search_vector'
    FROM claims c
    WHERE id=ANY($1)
    ORDER BY confidence DESC
    LIMIT $2";
        for row in db.query(RELATED_CLAIMS, &[&claims, &k.saturating_mul(2)])? {
            let c: Claim = from_value(row.get(0))?;
            hits.push(QueryHit::from_claim(&c));
            ids.extend(c.evidence_ids)
        }
        const RELATED_EVIDENCE: &str = "
    SELECT to_jsonb(e)-'search_vector'
    FROM evidence e
    WHERE id=ANY($1)
    ORDER BY confidence DESC
    LIMIT $2";
        for row in db.query(RELATED_EVIDENCE, &[&ids, &k.saturating_mul(3)])? {
            let e = from_value(row.get(0))?;
            hits.push(QueryHit::from_evidence(&e));
            evidence.push(e);
        }
        hits.sort_by(|a, b| b.score.total_cmp(&a.score));
        hits.truncate(k as usize);
        Ok((hits, evidence))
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
