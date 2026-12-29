mod common;
use anyhow::Result;
use common::*;
use llm_kg::*;
use serde_json::{Value, from_value, json};
use std::{collections::HashSet, fs, path::Path};

#[test]
fn legacy_ids_and_markdown_are_stable() -> Result<()> {
    let (_tmp, s) = workspace();
    let path = s.workspace.join("housing.md");
    let r = s.ingest_source(&path)?;
    assert_eq!(r.claims[0].id, "claim_a7e70a4d8a1c");
    assert_eq!(r.evidence[0].id, "ev_a7e70a4d8a1c");
    assert_eq!(r.relations[0].id, "rel_a4fcc770dfbd");
    assert_eq!(r.wiki_page.id, "wiki_12e63df2ff85");
    assert_eq!(fs::read_to_string(&path)?, HOUSING);
    let kinds: HashSet<_> = r.wiki_pages.iter().map(|p| p.page_type.as_str()).collect();
    assert_eq!(
        kinds,
        HashSet::from(["entity", "concept", "synthesis", "comparison", "source"])
    );
    for p in r.wiki_pages {
        assert_eq!(fs::read_to_string(s.workspace.join(p.path))?, p.content_md)
    }
    assert!(s.workspace.join("wiki/index.md").exists());
    assert!(s.workspace.join("wiki/log.md").exists());
    assert_eq!(s.ingest_source(&path)?.document.id, r.document.id);
    assert_eq!(s.store().load::<Claim>()?.len(), 3);
    Ok(())
}

#[test]
fn query_and_export_match_legacy_trace() -> Result<()> {
    let (_tmp, s) = workspace();
    s.ingest_source(&s.workspace.join("housing.md"))?;
    let r = s.query_knowledge("What affects Housing Project Alpha?", 5, "local", true)?;
    assert!(!r.evidence.is_empty());
    assert_eq!(r.trace_id.as_deref(), Some("trace_985de8785876"));
    let id = r.trace_id.unwrap();
    let t = s.trace_query(&id)?;
    assert_eq!(t.hits.len(), 5);
    assert_eq!(t.answer, r.answer);
    assert_eq!(s.list_reasoning_traces()?.len(), 1);
    let e = s.export_reasoning_trace(&id)?;
    assert_eq!(e["final_answer"], t.answer);
    assert_eq!(e["reusable"], false);
    assert!(e["reasoning_steps"][0].get("relation_ids").is_none());
    assert!(
        s.query_knowledge("traffic", 2, "basic", false)?
            .trace_id
            .is_none()
    );
    assert!(s.query_knowledge("traffic", 2, "global", true).is_err());
    assert!(
        s.query_knowledge("???", 2, "basic", false)?
            .answer
            .starts_with("No matching")
    );
    Ok(())
}

#[test]
fn text_chunks_are_unicode_windows_with_overlap() -> Result<()> {
    let (_tmp, s) = workspace();
    let path = s.workspace.join("doc.txt");
    fs::write(&path, "甲乙丙丁. ".repeat(80))?;
    let doc = readers::read_source(&path, &s)?;
    let units = readers::chunk_document(&doc, 120, 20)?;
    assert!(units.len() > 1);
    assert_eq!(units[0].end_char - units[1].start_char, 20);
    assert_eq!(units[0].id, readers::chunk_document(&doc, 120, 20)?[0].id);
    assert_eq!(units[0].token_count, 20);
    assert!(readers::chunk_document(&doc, 5, 5).is_err());
    Ok(())
}

#[test]
fn readers_reject_missing_empty_and_unsupported_sources() -> Result<()> {
    let (_tmp, s) = workspace();
    for filename in ["empty.txt", "data.csv", "unknown.json", "missing.pdf"] {
        let path = s.workspace.join(filename);
        if filename != "missing.pdf" {
            fs::write(&path, if filename == "empty.txt" { "" } else { "{}" })?
        }
        assert!(s.ingest_source(&path).is_err())
    }
    assert!(readers::read_source(&s.workspace, &s).is_err());
    Ok(())
}

#[test]
fn typed_records_validate_bounds_and_defaults() -> Result<()> {
    let c: Claim = from_value(json!({"id": "one", "text": "ok", "confidence": 0.9}))?;
    assert_eq!(c.governance.review_state, "auto_accepted");
    assert_eq!(c.governance.version, 1);
    assert_eq!(c.governance.created_by, "system");
    for (k, v) in [
        ("confidence", json!(1.2)),
        ("review_state", json!("other")),
        ("status", json!("unknown")),
    ] {
        let mut raw = json!(c);
        raw[k] = v;
        assert!(from_value::<Claim>(raw).is_err());
    }
    Ok(())
}

#[test]
fn storage_deduplicates_and_empty_batches_preserve_data() -> Result<()> {
    let (_tmp, s) = workspace();
    let mut c: Claim = from_value(json!({"id": "c", "text": "one", "confidence": 1}))?;
    s.store().upsert(&[c.clone()])?;
    c.text = "two".into();
    s.store().upsert(&[c])?;
    s.store().upsert::<Claim>(&[])?;
    let rows = s.store().load::<Claim>()?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].text, "two");
    fs::write(s.workspace.join("graph_store/claims.jsonl"), "\n{bad}\n")?;
    assert!(
        s.store()
            .load::<Claim>()
            .unwrap_err()
            .to_string()
            .contains("claims.jsonl:2")
    );
    Ok(())
}

#[test]
fn changed_source_drafts_retirement() -> Result<()> {
    let (_tmp, s) = workspace();
    let path = s.workspace.join("housing.md");
    let old = s.ingest_source(&path)?;
    fs::write(&path, "Policy Gamma affects Housing Project Alpha.")?;
    let r = s.ingest_source(&path)?;
    assert!(
        r.proposals
            .iter()
            .any(|p| p.target_id.as_ref() == Some(&old.claims[0].id)
                && p.proposal_type == "retire_claim")
    );
    assert_eq!(s.store().load::<Claim>()?[0].status, "active");
    Ok(())
}

#[test]
fn import_binding_and_context() -> Result<()> {
    let (_tmp, s) = workspace();
    let r = s.ingest_import_payload(Path::new("task.json"), &claw())?;
    assert_eq!(r.ingest_status, "ingested");
    assert_eq!(r.request_id.as_deref(), Some("task_demo"));
    assert!(s.verify_object("evidence", "ev_demo")?.valid);
    let b = build_context_bundle("appeal", &s.workspace, 5)?;
    assert_eq!(b.facts[0].source_content_hash, "hash_demo");
    assert_eq!(b.facts[0].id, "claim_demo");
    assert!(json!(b)["generated_answer"].is_null());
    assert!(
        build_context_bundle("unrelated", &s.workspace, 5)?
            .facts
            .is_empty()
    );
    assert!(
        build_context_bundle("appeal", &s.workspace, 0)?
            .facts
            .is_empty()
    );
    assert!(s.list_reasoning_traces()?.is_empty());
    Ok(())
}

#[test]
fn empty_and_invalid_imports_are_not_facts() -> Result<()> {
    let (_tmp, s) = workspace();
    let path = Path::new("import.json");
    let empty = s.ingest_import_payload(path, &json!({"format": "llm-kg-import"}))?;
    assert_eq!(empty.ingest_status, "empty_import");
    for (key, v) in [
        ("quote", json!("fake")),
        ("source_content_hash", json!("wrong")),
        ("quote_start", Value::Null),
        ("quote_end", json!(500)),
    ] {
        let mut data = claw();
        data["evidence"][0][key] = v;
        let r = s.ingest_import_payload(path, &data)?;
        assert_eq!(r.evidence[0].governance.review_state, "pending_review");
        assert_eq!(r.claims[0].status, "uncertain");
        assert!(!s.verify_object("evidence", "ev_demo")?.valid);
        assert!(
            build_context_bundle("appeal", &s.workspace, 5)?
                .facts
                .is_empty()
        );
    }
    assert!(
        s.ingest_import_payload(path, &json!({"request_id": "../../outside"}))
            .is_err()
    );
    Ok(())
}

#[test]
fn conflicting_expired_unrelated_and_unapproved_facts_stay_unknown() -> Result<()> {
    let (_tmp, s) = workspace();
    for (key, v, reason) in [
        ("conflicts_with", json!(["c"]), "unresolved conflicts"),
        ("valid_to", json!("2020-01-01T00:00:00Z"), "validity window"),
        (
            "valid_from",
            json!("2999-01-01T00:00:00Z"),
            "validity window",
        ),
        ("source_ids", json!(["other"]), "no immutable"),
        ("review_state", json!("rejected"), "not an accepted"),
    ] {
        let mut p = claw();
        p["claims"][0][key] = v;
        s.ingest_import_payload(Path::new("task.json"), &p)?;
        let b = build_context_bundle("appeal", &s.workspace, 5)?;
        assert!(b.facts.is_empty());
        assert!(b.unknowns[0].contains(reason));
    }
    Ok(())
}

#[test]
fn chinese_context_respects_character_offsets() -> Result<()> {
    let (_tmp, s) = workspace();
    let mut p = claw();
    let quote = "服务延迟为 120 毫秒";
    p["documents"][0]["content"] = json!(format!("当前{quote}。"));
    p["claims"][0]["text"] = json!(quote);
    p["evidence"][0]["quote"] = json!(quote);
    p["evidence"][0]["quote_start"] = json!(2);
    p["evidence"][0]["quote_end"] = json!(2 + quote.chars().count());
    s.ingest_import_payload(Path::new("task.json"), &p)?;
    assert_eq!(
        build_context_bundle("当前服务延迟", &s.workspace, 5)?
            .facts
            .len(),
        1
    );
    Ok(())
}

#[test]
fn verify_and_trace_all_graph_types() -> Result<()> {
    let (_tmp, s) = workspace();
    let r = s.ingest_source(&s.workspace.join("housing.md"))?;
    for (kind, id) in [
        ("claim", &r.claims[0].id),
        ("relation", &r.relations[0].id),
        ("entity", &r.entities[0].id),
        ("wiki_page", &r.wiki_page.id),
    ] {
        assert!(s.verify_object(kind, id)?.valid);
        assert!(!s.verify_object(kind, "absent")?.valid);
    }
    let trace = s.trace_object("claim", &r.claims[0].id)?;
    let types: HashSet<_> = trace.nodes.iter().map(|n| n.kind.as_str()).collect();
    assert_eq!(
        types,
        HashSet::from(["source", "claim", "evidence", "relation"])
    );
    assert!(
        s.trace_object("relation", &r.relations[0].id)?
            .gaps
            .is_empty()
    );
    assert_eq!(
        s.trace_object("evidence", &r.evidence[0].id)?.nodes[1].kind,
        "source"
    );
    assert_eq!(
        s.trace_object("entity", "absent")?.gaps[0].code,
        "object_not_found"
    );
    Ok(())
}

#[test]
fn proposals_and_approved_plan_enforce_fields_and_audit() -> Result<()> {
    let (_tmp, s) = workspace();
    s.ingest_import_payload(Path::new("task.json"), &claw())?;
    let p = s.create_proposal(
        "claim",
        "claim_demo",
        json!({"text": "中文支持", "evidence_ids": ["ev_demo"]}),
    )?;
    assert_eq!(p.id, "prop_89883ba11551");
    assert_eq!(s.export_proposal(&p.id)?.target_type, "claim");
    assert_eq!(
        s.import_kee_decision(&json!({"proposal_id": p.id}))?["status"],
        "imported"
    );
    let mut plan = json!({
        "target_type": "claim",
        "target_id": "claim_demo",
        "payload": {
            "change": {"new_value": {"text": "new", "id": "forged", "created_by": "forged"}}
        }
    });
    assert_eq!(s.apply_kee_plan(&plan)?.status, "rejected");
    plan["approved"] = json!("false");
    assert_eq!(s.apply_update_plan(&plan)?.status, "rejected");
    plan["status"] = json!("approved");
    let applied = s.apply_update_plan(&plan)?;
    assert_eq!(applied.status, "applied");
    let c = &s.store().load::<Claim>()?[0];
    assert_eq!(c.text, "new");
    assert_eq!(c.id, "claim_demo");
    assert_eq!(c.governance.version, 2);
    assert_eq!(c.governance.created_by, "system");
    assert_eq!(c.governance.updated_by, "llm-kee");
    assert_eq!(
        s.store().load::<AuditEvent>()?.last().unwrap().event_type,
        "apply"
    );
    plan["operation"] = json!("retire_claim");
    s.apply_update_plan(&plan)?;
    assert_eq!(s.store().load::<Claim>()?[0].status, "outdated");
    Ok(())
}

#[test]
fn approved_updates_cover_relation_entity_evidence_and_wiki() -> Result<()> {
    let (_tmp, s) = workspace();
    let r = s.ingest_source(&s.workspace.join("housing.md"))?;
    for (kind, id, k, v) in [
        ("relation", &r.relations[0].id, "predicate", "supports"),
        ("entity", &r.entities[0].id, "name", "Updated"),
        ("evidence", &r.evidence[0].id, "section", "new"),
        ("wiki_page", &r.wiki_page.id, "content_md", "# Updated"),
    ] {
        let plan = json!({
            "decision": "approved",
            "target_id": id,
            "target_type": kind,
            "payload": {"proposed_change": {(k):v}}
        });
        assert_eq!(s.apply_update_plan(&plan)?.status, "applied");
    }
    assert_eq!(s.store().load::<Relation>()?[0].predicate, "supports");
    assert_eq!(s.store().load::<Entity>()?[0].name, "Updated");
    assert_eq!(
        s.store().load::<Evidence>()?[0].section.as_deref(),
        Some("new")
    );
    assert_eq!(
        fs::read_to_string(s.workspace.join(&r.wiki_page.path))?,
        "# Updated"
    );
    assert!(
        s.apply_update_plan(&json!({
            "approved": true,
            "target_id": r.wiki_page.id,
            "target_type": "wiki_page",
            "payload": {"change": {"path": "../escape.md"}}
        }))
        .is_err()
    );
    Ok(())
}

#[test]
fn lint_finds_broken_links_and_references() -> Result<()> {
    let (_tmp, s) = workspace();
    let mut r = s.ingest_source(&s.workspace.join("housing.md"))?;
    r.claims[0].evidence_ids.clear();
    r.claims[1].evidence_ids = vec!["bad".into()];
    let rel = &mut r.relations[0];
    rel.claim_ids = vec!["bad".into()];
    rel.evidence_ids = vec!["bad".into()];
    rel.object_id = "bad".into();
    s.store().upsert(&r.claims)?;
    s.store().upsert(&r.relations)?;
    fs::write(s.workspace.join("wiki/manual.md"), "[[Missing]]")?;
    let codes: HashSet<_> = s.lint_workspace()?.into_iter().map(|i| i.code).collect();
    for code in [
        "claim_missing_evidence",
        "claim_bad_evidence_ref",
        "broken_wikilink",
        "relation_bad_object_ref",
        "relation_bad_claim_ref",
        "relation_bad_evidence_ref",
    ] {
        assert!(codes.contains(code))
    }
    assert!(!s.verify_claim(&r.claims[1].id)?.valid);
    assert!(!s.verify_object("relation", &r.relations[0].id)?.valid);
    assert_eq!(s.stats()?["extraction_quality"]["relation_validity"], "2/3");
    Ok(())
}

#[test]
fn prompts_and_embeddings() -> Result<()> {
    let (_tmp, s) = workspace();
    let folder = s.workspace.join("config/prompts");
    fs::create_dir_all(&folder)?;
    fs::write(folder.join("answer_basic.md"), "Use evidence")?;
    assert_eq!(s.prompt("answer_basic")?, "Use evidence");
    assert!(s.prompt("missing").is_err());
    let vecs = s.embed_texts(&["project", "project"])?;
    assert_eq!(vecs[0].len(), 1536);
    assert_eq!(vecs[0], vecs[1]);
    assert_eq!(vecs[0].iter().filter(|v| v.abs() == 1.).count(), 1);
    Ok(())
}

#[test]
fn toml_cli_environment_precedence() -> Result<()> {
    let (tmp, _) = workspace();
    fs::write(
        tmp.path().join("llm_kg.toml"),
        "[query]\ndefault_mode='basic'\ntop_k=1\n",
    )?;
    let out = cli(tmp.path()).args(["query", "abc", "--json"]).output()?;
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout)?["mode"],
        "basic"
    );
    let out = cli(tmp.path())
        .env("LLM_KG_QUERY_MODE", "local")
        .args(["--json", "query", "abc"])
        .output()?;
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout)?["mode"],
        "local"
    );
    fs::write(tmp.path().join("llm_kg.toml"), "llm=1")?;
    assert!(Settings::from_env(Some(tmp.path().into())).is_err());
    Ok(())
}

#[test]
fn ontology_exposes_original_diagnostic_codes() -> Result<()> {
    let (_dir, s) = workspace();
    let schema = s.ontology();
    let entity: Entity = from_value(json!({"id":"e","name":"sample","entity_type":"other"}))?;
    let edge: Relation = from_value(
        json!({"id":"r","subject_id":"e","object_id":"missing","predicate":"other","confidence":0.8}),
    )?;
    assert_eq!(
        schema.validate_entity(&entity)[0].code,
        "unknown_entity_type"
    );
    let issues = schema.validate_relation(&edge, &HashSet::from(["e"]));
    assert_eq!(issues[0].code, "unknown_relation_predicate");
    assert_eq!(issues[1].code, "relation_missing_object");
    Ok(())
}

#[test]
fn config_resolves_all_toml_sections() -> Result<()> {
    let (dir, _) = workspace();
    fs::write(
        dir.path().join("llm_kg.toml"),
        r#"
[llm]
provider="mock"
fallback_to_mock=true
[database]
url="postgresql://localhost/test"
[embedding]
provider="mock"
dimensions=512
[query]
top_k=7
default_mode="basic"
[kee]
enable_direct_adapter=false
workspace="kee"
[ontology]
profile="custom"
[governance]
enforce_evidence=false
enforce_relation_trace=false
[ocr]
provider="openai"
max_pages=9
timeout_seconds=12
[validation]
providers="gemini"
gemini_model="gemini-test"
xai_model="xai-test"
"#,
    )?;
    let s = Settings::from_env(Some(dir.path().into()))?;
    assert_eq!(s.query_default_mode, "basic");
    assert_eq!(s.top_k, 7);
    assert!(s.llm_fallback_to_mock);
    assert_eq!(s.embedding_dimensions, 512);
    assert!(!s.kee_enable_direct_adapter);
    assert_eq!(s.kee_workspace.as_deref(), Some(Path::new("kee")));
    assert_eq!(s.ontology_profile, "custom");
    assert!(!s.governance_enforce_evidence && !s.governance_enforce_relation_trace);
    assert_eq!(s.ocr_max_pages, 9);
    assert_eq!(s.ocr_timeout_seconds, 12);
    assert_eq!(s.validation_providers, "gemini");
    assert_eq!(s.gemini_model, "gemini-test");
    assert_eq!(s.xai_model, "xai-test");
    Ok(())
}

#[test]
fn stats_uses_resolved_workspace_and_integer_zero_for_no_entities() -> Result<()> {
    let (dir, _) = workspace();
    let result = cli(dir.path()).args(["--json", "stats"]).output()?;
    assert!(result.status.success());
    let stats: Value = serde_json::from_slice(&result.stdout)?;
    assert_eq!(stats["workspace"], json!(dir.path().canonicalize()?));
    assert_eq!(stats["extraction_quality"]["noisy_entity_ratio"], json!(0));
    Ok(())
}
