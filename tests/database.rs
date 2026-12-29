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
