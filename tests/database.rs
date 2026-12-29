mod common;
use anyhow::{Context, Result};
use common::*;
use serde_json::json;
use std::path::Path;

#[test]
fn cli_requires_database_url() -> Result<()> {
    let (tmp, _) = workspace();
    assert_eq!(
        cli(tmp.path())
            .args(["db", "status"])
            .output()?
            .status
            .code(),
        Some(2)
    );
    Ok(())
}

#[test]
#[ignore = "requires a dedicated LLM_KG_TEST_DATABASE_URL with pgvector"]
fn postgres_end_to_end() -> Result<()> {
    let (_tmp, mut s) = workspace();
    s.database_url =
        Some(std::env::var("LLM_KG_TEST_DATABASE_URL").context("Set a dedicated test database")?);
    let db = s.database().unwrap();
    db.migrate(Path::new("migrations"))?;
    db.migrate(&s.workspace.join("migrations"))?;
    let file = s.workspace.join("housing.md");
    let r = s.ingest_source(&file)?;
    s.ingest_source(&file)?;
    s.ingest_import_payload(Path::new("test.json"), &claw())?;
    assert!(s.verify_object("evidence", "ev_demo")?.valid);
    assert!(s.verify_object("relation", &r.relations[0].id)?.valid);
    let basic = s.query_knowledge("Project Alpha", 3, "basic", false)?;
    assert!(basic.hits.iter().any(|h| h.kind == "text_unit"));
    for mode in ["basic", "local"] {
        let result = s.query_knowledge("appeal", 5, mode, false)?;
        assert!(
            result
                .hits
                .iter()
                .any(|h| h.id == "claim_demo" || h.id == "ev_demo")
        );
        assert!(result.evidence.iter().any(|e| e.id == "ev_demo"));
    }
    let mut conn = db.connect()?;
    // The fixture fits in a handful of pages. Check path eligibility independently of small-table cost estimates.
    let mut probe = conn.transaction()?;
    probe.batch_execute(
        "SET LOCAL enable_seqscan=off;SET LOCAL enable_bitmapscan=off;SET LOCAL enable_sort=off;",
    )?;
    let plan: serde_json::Value = probe
        .query_one(
            "EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON)
         WITH nearest AS MATERIALIZED (
           SELECT record_id,embedding <=> $1::text::vector AS distance
           FROM embeddings WHERE record_type=ANY($2) AND ($4::text IS NULL OR model=$4)
           ORDER BY embedding <=> $1::text::vector LIMIT $3)
         SELECT * FROM nearest WHERE distance<1",
            &[
                &serde_json::to_string(&s.embed_texts(&["appeal"])?[0])?,
                &vec!["claim", "evidence", "entity"],
                &32_i64,
                &s.embedding_model,
            ],
        )?
        .get(0);
    assert!(plan.to_string().contains("idx_embeddings_hnsw"));
    probe.rollback()?;
    conn.execute(
        "DELETE FROM embeddings WHERE record_type='claim' AND record_id='claim_demo'",
        &[],
    )?;
    assert!(db.backfill(&s)? >= 1);
    assert_eq!(db.backfill(&s)?, 0);
    let cmd = json!({
        "run_id": "run",
        "decision_id": "dec",
        "input": {"claim_ids": ["claim_demo"], "evidence_snapshot_hash": "hash"}
    });
    let scoped = s.query_runtime("appeal", 5, "local", true, &cmd)?;
    let trace = s.trace_query(scoped.trace_id.as_ref().unwrap())?;
    assert_eq!(trace.run_id.as_deref(), Some("run"));
    assert_eq!(trace.evidence_snapshot_hash.as_deref(), Some("hash"));
    let local = s.query_knowledge("Project Alpha", 20, "local", true)?;
    for kind in ["entity", "claim", "relation", "evidence"] {
        assert!(local.hits.iter().any(|h| h.kind == kind))
    }
    let p = s.create_proposal("claim", "claim_demo", json!({"confidence": 0.85}))?;
    assert_eq!(s.export_proposal(&p.id)?.id, p.id);
    let result = s.apply_update_plan(&json!({
        "target_type": "claim",
        "target_id": "claim_demo",
        "approved": true,
        "payload": {"change": {"confidence": 0.85}}
    }))?;
    assert_eq!(result.audit_event_ids.len(), 2);
    assert_eq!(s.verify_claim("claim_demo")?.confidence, Some(0.85));
    let status = db.status()?;
    assert_eq!(status["migrated"], true);
    assert!(status["audit_events"].as_u64().unwrap() > 0);
    assert!(status["embeddings"].as_u64().unwrap() > 0);
    Ok(())
}
