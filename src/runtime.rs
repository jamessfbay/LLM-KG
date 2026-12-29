//! Durable RuntimeEvent v1 protocol for CLI callers.
use super::*;
use std::io::Write;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct PermissionProfile {
    pub network_access: bool,
    pub writable_roots: Vec<String>,
    pub readable_roots: Vec<String>,
    pub environment_allowlist: Vec<String>,
    pub mutates: bool,
    pub approval_required: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(default)]
pub struct Tenant {
    pub organization_id: String,
    pub workspace_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actor_id: Option<String>,
}

impl Default for Tenant {
    fn default() -> Self {
        Self {
            organization_id: "local".into(),
            workspace_id: "default".into(),
            actor_id: None,
        }
    }
}

#[derive(Deserialize, Serialize)]
pub struct RuntimeCommand {
    #[serde(default = "version")]
    pub protocol_version: String,
    pub command_id: String,
    pub correlation_id: String,
    pub decision_id: String,
    pub run_id: String,
    pub step_id: String,
    pub engine: String,
    pub operation: String,
    pub idempotency_key: String,
    pub input_hash: String,
    pub deadline_at: Option<String>,
    #[serde(default)]
    pub tenant_context: Tenant,
    pub permission_profile: PermissionProfile,
    #[serde(default)]
    pub input: serde_json::Map<String, Value>,
}

fn version() -> String {
    "1.0".into()
}

pub fn stable_hash(value: &Value) -> String {
    sha256(value.to_string())
}

pub struct Operation {
    command: RuntimeCommand,
    path: PathBuf,
    _lock: fs::File,
    receipt: Value,
    sequence: u64,
}

impl Operation {
    pub fn begin(workspace: &Path, command: RuntimeCommand) -> Result<Self> {
        ensure!(
            command.protocol_version == "1.0",
            "Expected RuntimeCommand 1.0"
        );
        ensure!(
            command.engine == "llm-kg",
            "Runtime command engine mismatch: {}",
            command.engine
        );
        let path = workspace
            .join(".llm_kg/operations")
            .join(format!("{}.json", sha256(&command.idempotency_key)));
        let lock = storage::lock(&path.with_extension("lock"), false)
            .context("operation with this idempotency key is already running")?;
        let mut receipt = json!({
            "idempotency_key": command.idempotency_key,
            "operation": command.operation,
            "input_hash": command.input_hash,
            "status": "running",
            "output": {},
            "started_at": Utc::now(),
            "completed_at": null
        });
        if path.try_exists()? {
            let existing: Value = serde_json::from_slice(&fs::read(&path)?)?;
            ensure!(
                existing["input_hash"] == command.input_hash,
                "idempotency key was already used with a different input hash"
            );
            if matches!(string(&existing["status"]), "succeeded" | "insufficient") {
                receipt = existing
            }
        }
        if receipt["status"] == "running" {
            storage::atomic(&path, &serde_json::to_vec_pretty(&receipt)?)?
        }
        Ok(Self {
            command,
            path,
            _lock: lock,
            receipt,
            sequence: 0,
        })
    }

    pub fn complete(&mut self, status: &str, output: Value) -> Result<()> {
        self.receipt["status"] = json!(status);
        self.receipt["completed_at"] = json!(Utc::now());
        self.receipt["output"] = output;
        storage::atomic(&self.path, &serde_json::to_vec_pretty(&self.receipt)?)
    }

    pub fn replayed(&self) -> bool {
        matches!(
            string(&self.receipt["status"]),
            "succeeded" | "insufficient"
        )
    }

    fn emit(
        &mut self,
        kind: &str,
        status: &str,
        payload: Value,
        error: Option<Value>,
    ) -> Result<()> {
        self.sequence += 1;
        let c = &self.command;
        let mut refs = json!({});
        if kind == "step.completed" || kind == "artifact.created" {
            for (k, v) in self.receipt["output"]
                .as_object()
                .context("Invalid receipt output")?
            {
                if v.is_string() || v.as_array().is_some_and(|a| a.iter().all(Value::is_string)) {
                    refs[k] = v.clone()
                }
            }
        }
        let mut event = json!({
            "protocol_version": "1.0",
            "event_id": format!("evt_{}",Uuid::new_v4().simple()),
            "sequence": self.sequence,
            "occurred_at": Utc::now(),
            "correlation_id": c.correlation_id,
            "decision_id": c.decision_id,
            "run_id": c.run_id,
            "step_id": c.step_id,
            "engine": c.engine,
            "operation": c.operation,
            "tenant_context": c.tenant_context,
            "kind": kind,
            "status": status,
            "references": refs,
            "payload": payload
        });
        if let Some(error) = error {
            event["error"] = error
        }
        let mut stdout = std::io::stdout().lock();
        writeln!(stdout, "{event}")?;
        stdout.flush()?;
        Ok(())
    }

    fn fail(&mut self, status: &str, code: &str, message: &str) -> Result<()> {
        self.complete(status, json!({"error": message}))?;
        self.emit(
            "step.failed",
            status,
            json!({}),
            Some(json!({"code": code, "message": message, "retryable": true})),
        )
    }
}

pub fn run(
    workspace: &Path,
    path: &Path,
    key: Option<&str>,
    name: &str,
    execute: impl FnOnce(&Value) -> Result<(Value, bool)>,
) -> Result<u8> {
    let mut command: RuntimeCommand = serde_json::from_slice(&fs::read(path)?)?;
    if let Some(key) = key {
        command.idempotency_key = key.into()
    }
    let input = json!(command);
    let mut op = Operation::begin(workspace, command)?;
    if op.replayed() {
        let status = string(&op.receipt["status"]).to_owned();
        op.emit("step.completed", &status, json!({"replayed": true}), None)?;
        return Ok(0);
    }
    op.emit("step.started", "running", json!({"command": name}), None)?;
    let current = Arc::new(Mutex::new(op));
    let weak = Arc::downgrade(&current);
    ctrlc::set_handler(move || {
        if let Some(state) = weak.upgrade()
            && let Ok(mut op) = state.lock()
            && !op.replayed()
        {
            let _ = op.fail("interrupted", "interrupted", "LLM-KG operation interrupted");
        }
        std::process::exit(130)
    })?;
    let result = execute(&input);
    let mut op = current
        .lock()
        .map_err(|_| anyhow::anyhow!("Runtime lock failed"))?;
    match result {
        Ok((output, success)) => {
            let mut counts = json!({});
            for (key, value) in output.as_object().context("Expected runtime output")? {
                if let Some(name) = key.strip_suffix("_ids")
                    && let Some(items) = value.as_array()
                {
                    counts[format!("{name}_count")] = json!(items.len())
                }
            }
            let status = if success { "succeeded" } else { "insufficient" };
            op.complete(status, output)?;
            if op.receipt["output"]["artifact_path"].is_string() {
                op.emit("artifact.created", status, json!({}), None)?
            }
            op.emit("step.completed", status, counts, None)?;
            Ok(0)
        }
        Err(error) => {
            op.fail("failed", "kg_failed", &format!("{error:#}"))?;
            Ok(1)
        }
    }
}
