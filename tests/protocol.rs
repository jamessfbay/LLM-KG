mod common;
use anyhow::Result;
use common::*;
use llm_kg::{rpc::*, runtime::*, *};
use serde_json::{Value, from_value, json};
use std::{fs, net::TcpListener, path::Path, process::Command, time::Duration};

fn command() -> Value {
    serde_json::from_str(include_str!("fixtures/runtime_command_v1.json")).unwrap()
}

fn request() -> Value {
    json!({
        "protocol_version": "3.5",
        "protocol_schema_hash": SCHEMA_HASH,
        "engine": "llm-kg",
        "command": {
            "protocol_version": "3.5",
            "command_id": "cmd",
            "run_id": "run",
            "adapter_id": "kg",
            "capability": "context_provider",
            "operation": "context",
            "input": {"objective": "appeal"},
            "input_hash": "a".repeat(64),
            "idempotency_key": "context-1",
            "authorization_permit": null,
            "fencing": {},
            "lease_token": 2,
            "deadline": chrono::Utc::now().timestamp_millis()+60000
        }
    })
}

#[test]
fn runtime_locks_replays_and_rejects_conflicts() -> Result<()> {
    let (dir, _) = workspace();
    let start = || Operation::begin(dir.path(), from_value(command())?);
    let mut op = start()?;
    assert!(start().is_err());
    op.complete("succeeded", json!({"claim_ids": ["x"]}))?;
    drop(op);
    assert!(start()?.replayed());
    let mut data = command();
    data["input_hash"] = json!("different");
    assert!(Operation::begin(dir.path(), from_value(data)?).is_err());
    Ok(())
}

#[test]
fn event_stream_ingest_replay_and_failure() -> Result<()> {
    let (tmp, s) = workspace();
    let path = tmp.path().join("cmd.json");
    fs::write(&path, command().to_string())?;
    let source = tmp.path().join("housing.md");
    let run = |key: &str| {
        cli(tmp.path())
            .args(["--event-stream", "--runtime-context"])
            .arg(&path)
            .args(["--idempotency-key", key, "ingest"])
            .arg(&source)
            .output()
    };
    let first = run("new")?;
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let lines: Vec<Value> = String::from_utf8(first.stdout)?
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["kind"], "step.started");
    assert_eq!(
        lines[0]["tenant_context"],
        json!({"organization_id": "local", "workspace_id": "default"})
    );
    assert_eq!(lines[1]["sequence"], 2);
    assert_eq!(lines[1]["payload"]["claim_count"], 3);
    assert_eq!(lines[1]["references"]["claim_ids"][0], "claim_a7e70a4d8a1c");
    fs::write(&source, "")?;
    let replay: Value = serde_json::from_slice(&run("new")?.stdout)?;
    assert_eq!(replay["payload"]["replayed"], true);
    let fail = run("failed")?;
    assert!(!fail.status.success());
    let last: Value =
        serde_json::from_str(String::from_utf8(fail.stdout)?.lines().last().unwrap())?;
    assert_eq!(last["error"]["code"], "kg_failed");
    assert_eq!(s.store().load::<Document>()?.len(), 1);
    Ok(())
}

#[test]
fn scoped_query_retains_provenance_and_diversity() -> Result<()> {
    let (dir, s) = workspace();
    let mut claims = vec![];
    let mut evidence = vec![];
    for (i, source) in ["current", "current", "independent", "old"]
        .iter()
        .enumerate()
    {
        claims.push(from_value::<Claim>(json!({
            "id": format!("c{i}"),
            "text": "claim",
            "confidence": 0.9,
            "source_ids": [source],
            "evidence_ids": [format!("ev{i}")]
        }))?);
        evidence.push(from_value::<Evidence>(json!({
            "id": format!("ev{i}"),
            "source_id": source,
            "quote": "evidence",
            "confidence": 0.9
        }))?);
    }
    s.store().upsert(&claims)?;
    s.store().upsert(&evidence)?;
    let mut cmd = command();
    cmd["input"] = json!({
        "claim_ids": ["c0","c1","c2"],
        "import_request_id": "task",
        "evidence_snapshot_hash": "snapshot"
    });
    cmd["tenant_context"] =
        json!({"organization_id": "org", "workspace_id": "work", "actor_id": "user"});
    let path = dir.path().join("cmd.json");
    fs::write(&path, cmd.to_string())?;
    let out = cli(dir.path())
        .args(["--event-stream", "--runtime-context"])
        .arg(&path)
        .args(["query", "project", "--top-k", "2"])
        .output()?;
    let last: Value = serde_json::from_str(String::from_utf8(out.stdout)?.lines().last().unwrap())?;
    assert_eq!(last["tenant_context"], cmd["tenant_context"]);
    assert_eq!(last["status"], "succeeded");
    assert_eq!(last["references"]["claim_ids"], json!(["c0", "c2"]));
    let t = s.trace_query(last["references"]["trace_id"].as_str().unwrap())?;
    assert_eq!(t.used_evidence_ids, ["ev0", "ev2"]);
    assert_eq!(t.input_claim_ids, ["c0", "c1", "c2"]);
    assert_eq!(t.import_request_id.as_deref(), Some("task"));
    assert_eq!(t.evidence_snapshot_hash.as_deref(), Some("snapshot"));
    cmd["input"] = json!({"claim_ids": ["missing"]});
    assert!(
        s.query_runtime("question", 3, "local", true, &cmd)?
            .trace_id
            .is_none()
    );
    Ok(())
}

#[test]
fn rpc_replay_refreshes_lease_and_command_only() -> Result<()> {
    let (tmp, s) = workspace();
    s.ingest_import_payload(Path::new("task.json"), &claw())?;
    let mut req = request();
    let first = invoke(from_value(req.clone())?, tmp.path()).unwrap();
    req["command"]["command_id"] = json!("retry");
    req["command"]["lease_token"] = json!(7);
    let second = invoke(from_value(req.clone())?, tmp.path()).unwrap();
    assert_eq!(first["reply"]["output"]["facts"][0]["id"], "claim_demo");
    assert_eq!(first["reply"]["output"], second["reply"]["output"]);
    assert_eq!(first["replayed"], false);
    assert_eq!(second["replayed"], true);
    assert_eq!(second["reply"]["lease_token"], 7);
    assert_eq!(second["reply"]["command_id"], "retry");
    req["command"]["input_hash"] = json!("b".repeat(64));
    assert_eq!(
        invoke(from_value(req)?, tmp.path()).unwrap_err().1,
        "idempotency_conflict"
    );
    Ok(())
}

#[test]
fn rpc_only_allows_fresh_context_requests() -> Result<()> {
    let (dir, _) = workspace();
    for (pointer, bad, code) in [
        ("/engine", json!("llm-kee"), "engine_mismatch"),
        ("/protocol_schema_hash", json!("other"), "schema_mismatch"),
        (
            "/command/operation",
            json!("query"),
            "unsupported_operation",
        ),
        ("/command/input_hash", json!("bad"), "invalid_input_hash"),
        ("/command/deadline", json!(0), "deadline_expired"),
        (
            "/command/authorization_permit",
            json!({}),
            "authority_rejected",
        ),
    ] {
        let mut r = request();
        *r.pointer_mut(pointer).unwrap() = bad;
        assert_eq!(invoke(from_value(r)?, dir.path()).unwrap_err().1, code)
    }
    let mut r = request();
    r["model_gateway"] = json!({});
    assert_eq!(
        invoke(from_value(r.clone())?, dir.path()).unwrap_err().1,
        "gateway_rejected"
    );
    r["extra"] = json!(42);
    assert!(from_value::<RpcRequest>(r).is_err());
    Ok(())
}

#[test]
#[ignore = "requires loopback sockets"]
fn rpc_http_auth_routes_and_replay() -> Result<()> {
    struct Server(std::process::Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let (tmp, _) = workspace();
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    let token = "test".repeat(10);
    let _server = Server(
        Command::new(env!("CARGO_BIN_EXE_llm-kg-rpc"))
            .env_clear()
            .env("NOX_ENGINE_RPC_TOKEN", &token)
            .arg("--workspace")
            .arg(tmp.path())
            .arg("--port")
            .arg(port.to_string())
            .spawn()?,
    );
    let url = format!("http://127.0.0.1:{port}");
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()?;
    let health = || client.get(format!("{url}/healthz"));
    for _ in 0..100 {
        if health().send().is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(30))
    }
    assert_eq!(health().send()?.status(), 401);
    assert_eq!(
        health().bearer_auth(&token).send()?.json::<Value>()?["action_authority"],
        false
    );
    let post = || {
        client
            .post(format!("{url}/v3.5/invoke"))
            .bearer_auth(&token)
    };
    assert_eq!(post().send()?.status(), 413);
    assert_eq!(post().json(&json!({})).send()?.status(), 400);
    for replayed in [false, true] {
        assert_eq!(
            post().json(&request()).send()?.json::<Value>()?["replayed"],
            replayed
        )
    }
    Ok(())
}

#[test]
fn invalid_scope_cannot_fall_back_to_global_search() -> Result<()> {
    let (tmp, s) = workspace();
    s.ingest_source(&tmp.path().join("housing.md"))?;
    for malformed in [json!("claim"), json!([123]), json!(null)] {
        let cmd = json!({"input":{"claim_ids":malformed}});
        assert!(s.query_runtime("Alpha", 5, "local", true, &cmd).is_err());
    }
    assert!(s.list_reasoning_traces()?.is_empty());
    Ok(())
}

#[test]
fn streamed_verification_trace_and_export() -> Result<()> {
    let (tmp, s) = workspace();
    let r = s.ingest_source(&tmp.path().join("housing.md"))?;
    let result = s.query_knowledge("Project Alpha", 20, "local", true)?;
    let id = result.trace_id.unwrap();
    let path = tmp.path().join("command.json");
    fs::write(&path, command().to_string())?;
    for (key, args, status) in [
        ("verify", ["verify", "claim", &r.claims[0].id], "succeeded"),
        ("bad", ["verify", "claim", "missing"], "insufficient"),
        ("trace", ["trace", "claim", &r.claims[0].id], "succeeded"),
        ("query", ["trace", "query", &id], "succeeded"),
        ("export", ["traces", "export", &id], "succeeded"),
    ] {
        let out = cli(tmp.path())
            .args(["--event-stream", "--runtime-context"])
            .arg(&path)
            .args(["--idempotency-key", key])
            .args(args)
            .output()?;
        let last: Value =
            serde_json::from_str(String::from_utf8(out.stdout)?.lines().last().unwrap())?;
        assert_eq!(last["status"], status);
        assert_eq!(last["kind"], "step.completed");
    }
    Ok(())
}

#[test]
fn rpc_fresh_keys_reload_governance_while_retries_replay() -> Result<()> {
    let (dir, s) = workspace();
    let mut result = s.ingest_import_payload(Path::new("demo.json"), &claw())?;
    let call = |key: &str| -> Result<Value> {
        let mut msg = request();
        msg["command"]["idempotency_key"] = json!(key);
        Ok(invoke(from_value(msg)?, dir.path()).unwrap()["reply"]["output"]["facts"].clone())
    };
    assert_eq!(call("a")?.as_array().unwrap().len(), 1);
    result.claims[0].status = "outdated".into();
    s.store().upsert(&result.claims)?;
    assert_eq!(call("b")?, json!([]));
    assert_eq!(call("a")?.as_array().unwrap().len(), 1);
    let dest = dir.path().join("backup");
    s.store().export_history(&dest)?;
    let mut old = request();
    old["command"]["idempotency_key"] = json!("a");
    assert_eq!(invoke(from_value(old)?, &dest).unwrap()["replayed"], true);
    Ok(())
}

#[test]
#[ignore = "requires loopback sockets"]
fn rpc_isolates_receipts_snapshots_and_health_tokens() -> Result<()> {
    struct Server(std::process::Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let (dir, mut s) = workspace();
    s.workspace = dir.path().join("tenants/blue");
    s.ingest_import_payload(&dir.path().join("example.json"), &claw())?;
    let policy = dir.path().join("policy.json");
    fs::write(
        &policy,
        json!([
            {"tenant":"blue","role":"reader","token_env":"BLUE"},
            {"tenant":"red","role":"reader","token_env":"RED"},
            {"tenant":"blue","role":"health","token_env":"PROBE"}
        ])
        .to_string(),
    )?;
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    let _server = Server(
        Command::new(env!("CARGO_BIN_EXE_llm-kg-rpc"))
            .env_clear()
            .env("LLM_KG_TENANTS", policy)
            .env("BLUE", "b".repeat(40))
            .env("RED", "r".repeat(40))
            .env("PROBE", "p".repeat(40))
            .arg("--workspace")
            .arg(dir.path())
            .arg("--port")
            .arg(port.to_string())
            .spawn()?,
    );
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()?;
    let url = format!("http://127.0.0.1:{port}");
    for _ in 0..100 {
        if client
            .get(format!("{url}/healthz"))
            .bearer_auth("p".repeat(40))
            .send()
            .is_ok_and(|r| r.status() == 200)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let payload = request();
    let send = |key: &str| {
        client
            .post(format!("{url}/v3.5/invoke"))
            .bearer_auth(key.repeat(40))
            .json(&payload)
            .send()
    };
    assert_eq!(send("p")?.status(), 403);
    assert_eq!(send("x")?.status(), 401);
    for replay in [false, true] {
        for (tenant, n) in [("b", 1), ("r", 0)] {
            let reply = send(tenant)?.error_for_status()?.json::<Value>()?;
            assert_eq!(reply["replayed"], replay);
            assert_eq!(
                reply["reply"]["output"]["facts"].as_array().unwrap().len(),
                n
            )
        }
    }
    Ok(())
}
