mod common;
use anyhow::Result;
use common::*;
use llm_kg::*;
use serde_json::{Value, json};
use std::{fs, path::Path};

#[test]
fn bilingual_terms_and_empty_queries_never_match_everything() -> Result<()> {
    let (dir, s) = workspace();
    let p = dir.path().join("test.md");
    fs::write(&p, "项目甲需要交通评估。AI 项目需要缴税。")?;
    let r = s.ingest_source(&p)?;
    assert_eq!(r.evidence.len(), 2);
    assert!(r.evidence.iter().all(|e| e.matches_span(&r.document)));
    for (q, n) in [
        ("交通评估", 1),
        ("税", 1),
        ("AI", 1),
        ("UX", 0),
        ("???", 0),
        ("", 0),
    ] {
        assert_eq!(
            build_context_bundle(q, dir.path(), 5)?.facts.len(),
            n,
            "{q}"
        );
        for mode in ["basic", "local"] {
            assert_eq!(
                !s.query_knowledge(q, 5, mode, false)?.hits.is_empty(),
                n > 0,
                "{q}"
            );
        }
    }
    Ok(())
}

#[test]
fn updates_refresh_postings_and_external_edits_invalidate_cache() -> Result<()> {
    let (dir, s) = workspace();
    let mut r = s.ingest_import_payload(Path::new("in.json"), &claw())?;
    s.store().refresh_index()?;
    let facts = |q| build_context_bundle(q, dir.path(), 5).map(|b| b.facts.len());
    assert_eq!(facts("appeal")?, 1);
    r.claims[0].text = "Newword".into();
    s.store().upsert(&r.claims)?;
    assert_eq!(facts("appeal")?, 0);
    assert_eq!(facts("newword")?, 1);
    r.evidence[0].governance.review_state = "pending_review".into();
    fs::write(
        dir.path().join("graph_store/evidence.jsonl"),
        serde_json::to_string(&r.evidence[0])?,
    )?;
    assert_eq!(facts("newword")?, 0);
    fs::write(dir.path().join("wiki/manual.md"), "Specialword")?;
    assert_eq!(
        s.query_knowledge("specialword", 1, "local", false)?
            .hits
            .len(),
        1
    );
    fs::write(dir.path().join("wiki/manual.md"), "Otherword")?;
    assert!(
        s.query_knowledge("specialword", 1, "local", false)?
            .hits
            .is_empty()
    );
    Ok(())
}

#[test]
fn ambiguous_quotes_stay_untrusted_and_unique_offsets_are_recovered() -> Result<()> {
    let (dir, s) = workspace();
    let mut data = claw();
    for k in ["quote_start", "quote_end"] {
        data["evidence"][0][k] = Value::Null;
    }
    data["documents"][0]["content"] = json!("中🙂 The project has an appeal filing.");
    let result = s.ingest_import_payload(Path::new("a.json"), &data)?;
    assert_eq!(result.evidence[0].quote_start, Some(3));
    assert_eq!(
        build_context_bundle("appeal", dir.path(), 1)?.facts.len(),
        1
    );
    data["documents"][0]["content"] =
        json!("The project has an appeal filing. The project has an appeal filing.");
    let result = s.ingest_import_payload(Path::new("a.json"), &data)?;
    assert_eq!(result.evidence[0].governance.review_state, "pending_review");
    assert!(
        build_context_bundle("appeal", dir.path(), 1)?
            .facts
            .is_empty()
    );
    Ok(())
}

#[test]
fn long_document_tail_is_searchable_and_anchored() -> Result<()> {
    let (dir, s) = workspace();
    let file = dir.path().join("long.txt");
    fs::write(
        &file,
        format!(
            "{}\nTailword requires Evidence Review.",
            "This sentence has been repeated. ".repeat(820)
        ),
    )?;
    let r = s.ingest_source(&file)?;
    let tail = r
        .evidence
        .iter()
        .find(|e| e.quote.contains("Tailword"))
        .unwrap();
    assert!(tail.quote_start.unwrap() > 24000 && tail.matches_span(&r.document));
    assert_eq!(
        build_context_bundle("tailword", dir.path(), 2)?.facts.len(),
        1
    );
    assert!(
        build_context_bundle("repeated", dir.path(), 2)?
            .facts
            .is_empty()
    );
    Ok(())
}

#[test]
fn graph_expansion_follows_a_verified_chain_and_stops_at_an_expired_edge() -> Result<()> {
    let (dir, s) = workspace();
    let file = dir.path().join("network.md");
    fs::write(
        &file,
        "Alpha requires Bravo. Bravo requires Charlie. Charlie requires Delta.",
    )?;
    let mut r = s.ingest_source(&file)?;
    let run = || s.query_knowledge("Alpha indirect chain", 12, "local", false);
    let hits = run()?.hits;
    assert!(
        hits.iter().any(|h| h.kind == "relation"
            && h.text.contains("Delta")
            && !h.evidence_ids.is_empty())
    );
    r.relations[1].valid_to = Some(chrono::Utc::now());
    s.store().upsert(&r.relations)?;
    assert!(
        !run()?
            .hits
            .iter()
            .any(|h| h.kind == "relation" && h.text.contains("Delta"))
    );
    Ok(())
}

#[test]
fn corroboration_counts_distinct_sources_with_exact_evidence() -> Result<()> {
    let (dir, s) = workspace();
    let mut id = String::new();
    for (i, name) in ["Bravo", "Bravo", "Charlie"].iter().enumerate() {
        let p = dir.path().join(format!("{i}.md"));
        fs::write(&p, format!("Alpha requires {name}.\nReference number {i}."))?;
        let r = s.ingest_source(&p)?;
        if i == 0 {
            id = r.claims[0].id.clone();
        }
    }
    let info = s.corroborate(&id)?;
    assert_eq!(info["multiple_sources"], true);
    assert_eq!(info["distinct_hashes"], 2);
    assert_eq!(info["other_values_for_review"].as_array().unwrap().len(), 1);
    Ok(())
}

#[test]
fn ledger_preserves_legacy_rows_and_exports_without_duplicates() -> Result<()> {
    let (dir, s) = workspace();
    s.ingest_import_payload(Path::new("demo.json"), &claw())?;
    let r = s.query_knowledge("appeal", 1, "local", true)?;
    let t = s.trace_query(r.trace_id.as_ref().unwrap())?;
    let path = dir.path().join("graph_store/reasoning_traces.jsonl");
    let mut old = t.clone();
    old.id = "legacy".into();
    let body = format!("{}\n{}\n", json!(old), json!(t));
    fs::write(&path, &body)?;
    s.query_knowledge("appeal", 1, "local", true)?;
    assert_eq!(s.list_reasoning_traces()?.len(), 2);
    assert_eq!(fs::read_to_string(path)?, body);
    let dest = dir.path().join("export");
    let child = cli(dir.path()).arg("export-history").arg(&dest).output()?;
    assert!(child.status.success());
    assert!(s.store().export_history(&dest).is_err());
    let legacy = Store(dest);
    assert_eq!(legacy.load::<ReasoningTrace>()?.len(), 2);
    assert_eq!(legacy.load::<AuditEvent>()?.len(), 1);
    Ok(())
}

#[test]
fn table_units_expose_source_and_cell_position() -> Result<()> {
    let (dir, s) = workspace();
    let file = dir.path().join("table.md");
    fs::write(&file, "| Column | Count |\n|---|---|\n| Buslane | 17 |")?;
    let r = s.ingest_source(&file)?;
    assert_eq!(
        r.document.metadata["table_cells"].as_array().unwrap().len(),
        4
    );
    let out = s.query_knowledge("Buslane", 10, "basic", false)?;
    assert!(
        out.hits
            .iter()
            .any(|h| h.kind == "text_unit" && h.title.as_ref().unwrap().contains("row 2 column 1"))
    );
    Ok(())
}

#[test]
fn explicit_claw_triples_create_edges_only_with_verified_claims() -> Result<()> {
    let (_dir, s) = workspace();
    let mut data = claw();
    for (field, text) in [
        ("subject", "Orchard"),
        ("predicate", "requires"),
        ("object", "Survey"),
    ] {
        data["claims"][0][field] = json!(text);
    }
    let r = s.ingest_import_payload(Path::new("source.json"), &data)?;
    assert_eq!(r.relations.len(), 1);
    assert_eq!(r.entities.len(), 2);
    let search = || s.query_knowledge("Orchard relationships", 8, "local", false);
    assert!(search()?.hits.iter().any(|h| h.kind == "relation"));
    data["claims"][0]["status"] = json!("outdated");
    let r = s.ingest_import_payload(Path::new("source.json"), &data)?;
    assert!(r.relations.is_empty());
    assert!(!search()?.hits.iter().any(|h| h.kind == "relation"));
    Ok(())
}

#[test]
fn concurrent_cold_readers_and_trace_writers_keep_every_query() -> Result<()> {
    let (dir, s) = workspace();
    s.ingest_source(&dir.path().join("housing.md"))?;
    let barrier = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        let jobs: Vec<_> = (0..8)
            .map(|i| {
                let (s, b) = (&s, &barrier);
                scope.spawn(move || {
                    b.wait();
                    s.query_knowledge(&format!("Project {i}"), 2, "local", true)
                })
            })
            .collect();
        for job in jobs {
            let result = job.join().unwrap()?;
            assert!(!result.hits.is_empty());
        }
        Ok::<_, anyhow::Error>(())
    })?;
    assert_eq!(s.list_reasoning_traces()?.len(), 8);
    Ok(())
}

#[test]
fn verified_relations_connect_evidence_on_separate_pages() -> Result<()> {
    let (_dir, s) = workspace();
    let text = "[Page 1 | native_text]\nOrchard requires Survey.\n\n[Page 2 | ocr_text]\nSurvey requires Review.";
    let data = json!({
        "format":"llm-kg-import","request_id":"pages",
        "documents":[{"id":"d","source_type":"pdf","hash":"version-a","title":"Drawing","source_path":"plan.pdf","content":text,"metadata":{"pdf_page_status":[]}}],
        "claims":[
          {"confidence":0.9,"id":"a","text":"Orchard requires Survey.","subject":"Orchard","predicate":"requires","object":"Survey","source_ids":["d"],"evidence_ids":["e1"]},
          {"confidence":0.9,"id":"b","text":"Survey requires Review.","subject":"Survey","predicate":"requires","object":"Review","source_ids":["d"],"evidence_ids":["e2"]}
        ],
        "evidence":[
            {"confidence":0.9,"id":"e1","source_id":"d","quote":"Orchard requires Survey."},
            {"confidence":0.9,"id":"e2","source_id":"d","quote":"Survey requires Review."}
        ]
    });
    s.ingest_import_payload(Path::new("pages.json"), &data)?;
    let out = s.query_knowledge("Orchard indirect chain", 12, "local", false)?;
    assert!(out.evidence.iter().any(|e| e.page_number == Some(1)));
    assert!(
        out.evidence
            .iter()
            .any(|e| e.page_number == Some(2) && e.source_mode == "ocr_text")
    );
    assert!(
        out.hits
            .iter()
            .any(|h| h.kind == "relation" && h.text.contains("Review"))
    );
    Ok(())
}
