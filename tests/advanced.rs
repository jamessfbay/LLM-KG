mod common;
use anyhow::Result;
use chrono::{Duration, Utc};
use common::*;
use llm_kg::*;
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path, process::Stdio};

fn seed(dir: &Path, s: &Settings) -> Result<Claim> {
    let mut p = claw();
    p["claims"][0]["subject"] = json!("Project");
    p["claims"][0]["predicate"] = json!("status");
    p["claims"][0]["object"] = json!("filed");
    s.ingest_import_payload(&dir.join("test.json"), &p)?;
    Ok(s.store().load::<Claim>()?.remove(0))
}

#[test]
fn history_separates_validity_from_observation_and_preserves_evidence() -> Result<()> {
    let (tmp, s) = workspace();
    let store = s.store();
    let mut c = seed(tmp.path(), &s)?;
    let start = Utc::now() - Duration::days(3);
    let end = start + Duration::days(2);
    c.valid_from = Some(start);
    c.valid_to = Some(end);
    store.upsert(&[c.clone()])?;
    let seen = store.begin_history()?;
    c.status = "active".into();
    c.governance.review_state = "rejected".into();
    store.upsert(&[c])?;
    let mut ev = store.load::<Evidence>()?;
    ev[0].quote = "bad".into();
    store.upsert(&ev)?;
    let get = |t, known| store.context_at("appeal", 5, t, known);
    assert_eq!(get(start, Some(seen))?.facts.len(), 1);
    assert!(get(end, Some(seen))?.facts.is_empty());
    assert!(get(start, None)?.facts.is_empty());
    assert!(get(start, Some(start)).is_err());
    assert!(get(start, Some(Utc::now() + Duration::days(1))).is_err());
    let cli_result = cli(tmp.path())
        .args([
            "--json",
            "context",
            "appeal",
            "--valid-at",
            &start.to_rfc3339(),
            "--known-at",
            &seen.to_rfc3339(),
        ])
        .output()?;
    assert_eq!(
        serde_json::from_slice::<Value>(&cli_result.stdout)?["facts"][0]["id"],
        "claim_demo"
    );
    Ok(())
}

#[test]
fn competing_value_blocks_even_when_peer_does_not_match_query() -> Result<()> {
    let (dir, s) = workspace();
    let mut peer = seed(dir.path(), &s)?;
    let query = || build_context_bundle("appeal", dir.path(), 5);
    assert_eq!(query()?.facts.len(), 1);
    peer.id = "second".into();
    peer.text = "Denied".into();
    peer.object = Some("denied".into());
    s.store().upsert(&[peer.clone()])?;
    assert_eq!(s.store().conflicts(Utc::now())?.len(), 1);
    assert!(query()?.facts.is_empty());
    assert!(s.store().communities()?.is_empty());
    assert!(
        s.store()
            .context_at("appeal", 5, Utc::now(), None)?
            .facts
            .is_empty()
    );
    peer.valid_to = Some(Utc::now());
    s.store().upsert(&[peer])?;
    assert_eq!(query()?.facts.len(), 1);
    Ok(())
}

#[test]
fn communities_and_html_keep_citations_and_escape_source_markup() -> Result<()> {
    let (dir, s) = workspace();
    let mut c = seed(dir.path(), &s)?;
    c.subject = Some("</script><script>bad()".into());
    s.store().upsert(&[c])?;
    let groups = s.store().communities()?;
    assert_eq!(groups[0].links[0].evidence, ["ev_demo"]);
    for mode in ["global", "hybrid", "auto", "basic", "local"] {
        assert!(!s.search("appeal", mode, 3)?.is_empty());
    }
    assert_eq!(s.search("overview", "auto", 1)?[0].id, "claim_demo");
    let path = dir.path().join("graph.html");
    s.store().export_graph(&path)?;
    assert!(!fs::read_to_string(&path)?.contains("<script>bad()"));
    assert!(s.store().export_graph(&path).is_err());
    Ok(())
}
#[test]
fn forgetting_recomputes_advice_without_changing_knowledge() -> Result<()> {
    let (_tmp, s) = workspace();
    let store = s.store();
    let id = store.remember("a", "retry upload", "failure")?;
    store.remember("a", "upload complete", "success")?;
    assert!(!store.forget("b", &id)?);
    assert!(store.recall("b", "upload", 5)?.is_empty());
    assert_eq!(store.recall("a", "upload", 5)?.len(), 2);
    assert_eq!(
        store.reflections("a")?["patterns"][0]["assessment"],
        "mixed results"
    );
    assert!(store.load::<Claim>()?.is_empty());
    assert!(store.forget("a", &id)?);
    assert_eq!(store.reflections("a")?["patterns"], json!([]));
    Ok(())
}
#[test]
fn visual_neighbors_use_pixels_and_handle_empty_and_invalid_inputs() -> Result<()> {
    let (dir, s) = workspace();
    let store = s.store();
    let create = |name: &str, rgb: [u8; 3]| -> Result<_> {
        let path = dir.path().join(name);
        image::RgbImage::from_pixel(12, 12, image::Rgb(rgb)).save(&path)?;
        Ok(path)
    };
    let a = create("a.png", [255, 0, 0])?;
    let b = create("b.jpg", [0, 0, 255])?;
    let q = create("q.png", [248, 4, 2])?;
    assert!(store.image_search(&q, 2)?.is_empty());
    store.image_add(&b)?;
    let id = store.image_add(&a)?;
    assert_eq!(store.image_search(&q, 1)?[0]["id"], id);
    assert!(store.image_add(&dir.path().join("housing.md")).is_err());
    assert!(VectorIndex::new(vec![vec![0.]]).is_err());
    assert!(
        VectorIndex::new(vec![vec![1.]])?
            .nearest(&[2., 1.], 1)
            .is_err()
    );
    Ok(())
}

#[test]
fn mcp_enforces_roles_directory_and_tool_schema() -> Result<()> {
    let (dir, _) = workspace();
    let policy = dir.path().join("policy.json");
    fs::write(&policy,json!([{"tenant":"blue","token_env":"BLUE","role":"writer"},{"tenant":"red","token_env":"RED","role":"reader"}]).to_string())?;
    let run = |key: &str, write: bool| -> Result<Vec<Value>> {
        let mut cmd = cli(dir.path());
        cmd.env("LLM_KG_TENANTS", &policy)
            .env("BLUE", "b".repeat(40))
            .env("RED", "r".repeat(40))
            .env("LLM_KG_MCP_TOKEN", key.repeat(40))
            .arg("mcp");
        if write {
            cmd.arg("--write");
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut stdin = child.stdin.take().unwrap();
        for msg in [
            json!({"jsonrpc":"2.0","method":"initialize","id":1,"params":{"protocolVersion":"2025-11-25"}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","method":"tools/list","id":2}),
            json!({"jsonrpc":"2.0","method":"tools/call","id":3,"params":{"name":"remember","arguments":{"text":"private"}}}),
            json!({"jsonrpc":"2.0","method":"tools/call","id":4,"params":{"name":"recall","arguments":{"question":"private"}}}),
            json!({"jsonrpc":"2.0","method":"tools/call","id":5,"params":{"name":"recall","arguments":{"question":"private","workspace":"../blue"}}}),
        ] {
            writeln!(stdin, "{msg}")?;
        }
        drop(stdin);
        let out = child.wait_with_output()?;
        anyhow::ensure!(out.status.success(), "startup denied");
        Ok(serde_json::Deserializer::from_slice(&out.stdout)
            .into_iter::<Value>()
            .collect::<Result<_, _>>()?)
    };
    let blue = run("b", true)?;
    assert_eq!(blue.len(), 5);
    assert_eq!(blue[1]["result"]["tools"].as_array().unwrap().len(), 6);
    assert_eq!(blue[2]["result"]["isError"], false);
    assert!(
        blue[3]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("private")
    );
    assert_eq!(blue[4]["result"]["isError"], true);
    let red = run("r", false)?;
    assert_eq!(red[2]["result"]["isError"], true);
    assert_eq!(red[3]["result"]["content"][0]["text"], "[]");
    assert!(run("r", true).is_err());
    assert!(run("x", false).is_err());
    fs::write(
        policy.clone(),
        r#"[{"tenant":"../blue","role":"writer","token_env":"BLUE"}]"#,
    )?;
    assert!(run("b", true).is_err());
    Ok(())
}

#[test]
fn positional_ranking_rewards_phrases_and_counts_distinct_missing_terms() {
    let index = PassageIndex::new(&["two one".into(), "one two".into()]);
    let results = index.search("one two unseen absent", &[], 2);
    assert_eq!(results[0].0, 1);
    let expected = (1. + 0.3 * 2. / 4. + 0.45 / 3.) / 61.;
    assert!((results[0].1 - expected).abs() < 1e-9);
    assert!(index.search("unseen", &[], 5).is_empty());
}

#[test]
fn global_index_rebuilds_on_time_boundaries_and_workspace_edits() -> Result<()> {
    let (dir, s) = workspace();
    let mut claim = seed(dir.path(), &s)?;
    let expiry = Utc::now() + Duration::days(1);
    claim.valid_to = Some(expiry);
    s.store().upsert(&[claim])?;
    let query = || s.search("appeal", "global", 2);
    assert_eq!(query()?.len(), 1);
    let db = rusqlite::Connection::open(dir.path().join(".llm_kg/communities-v1.sqlite3"))?;
    let stored: String = db.query_row("SELECT expires FROM stamp", [], |row| row.get(0))?;
    assert_eq!(stored, expiry.to_rfc3339());
    // Simulate crossing the recorded boundary without a flaky wall-clock sleep.
    db.execute_batch("DELETE FROM groups_cache; UPDATE stamp SET expires='2000-01-01T00:00:00Z'")?;
    assert_eq!(query()?.len(), 1);
    let mut evidence = s.store().load::<Evidence>()?;
    evidence[0].quote = "no match".into();
    s.store().upsert(&evidence)?;
    assert!(query()?.is_empty());
    Ok(())
}
