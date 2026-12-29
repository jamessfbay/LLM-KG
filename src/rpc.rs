//! NOX Runtime 3.5. The only operation available over HTTP is context lookup.
use super::*;
use access::{Grant, Role};
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
};
use std::sync::Arc;

pub const SCHEMA_HASH: &str = "8763bd987a97f020f05a220167c21052c23aae47677862a91778aedb2773f242";
const MAX_BYTES: usize = 8_000_000;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub protocol_version: String,
    pub command_id: String,
    pub run_id: String,
    pub attempt_id: Option<String>,
    pub adapter_id: String,
    pub capability: String,
    pub operation: String,
    pub input: Value,
    pub input_hash: String,
    pub idempotency_key: String,
    pub fencing: HashMap<String, i64>,
    pub lease_token: u64,
    pub deadline: i64,
    pub authorization_permit: Option<HashMap<String, Value>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RpcRequest {
    pub protocol_version: String,
    pub protocol_schema_hash: String,
    pub engine: String,
    pub command: Command,
    pub payload: Option<Value>,
    pub model_gateway: Option<HashMap<String, String>>,
}

#[derive(Debug)]
pub struct Problem(pub u16, pub &'static str, pub &'static str);
impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        (
            StatusCode::from_u16(self.0).unwrap(),
            Json(json!({"error": {"code": self.1, "message": self.2}})),
        )
            .into_response()
    }
}
const INVALID: Problem = Problem(
    400,
    "invalid_request",
    "request validation or engine operation failed",
);
const SIZE: Problem = Problem(
    413,
    "request_size",
    "request body is empty or exceeds the limit",
);

pub fn invoke(r: RpcRequest, workspace: &Path) -> Result<Value, Problem> {
    invoke_inner(r, workspace, None)
}
fn invoke_inner(
    r: RpcRequest,
    workspace: &Path,
    service: Option<&Service>,
) -> Result<Value, Problem> {
    static LIVE: LazyLock<retrieval::LiveIndex> = LazyLock::new(Default::default);
    let c = r.command;
    if r.protocol_version != "3.5" || c.protocol_version != "3.5" {
        return Err(INVALID);
    }
    if r.protocol_schema_hash != SCHEMA_HASH {
        return Err(Problem(
            409,
            "schema_mismatch",
            "engine RPC schema hash does not match",
        ));
    }
    if r.engine != "llm-kg" || !matches!(c.adapter_id.as_str(), "kg" | "llm-kg") {
        return Err(Problem(
            400,
            "engine_mismatch",
            "request is addressed to another engine",
        ));
    }
    if c.capability != "context_provider" || c.operation != "context" {
        return Err(Problem(
            400,
            "unsupported_operation",
            "KG RPC only accepts context_provider/context",
        ));
    }
    if r.model_gateway.is_some() {
        return Err(Problem(
            400,
            "gateway_rejected",
            "context provider cannot receive model gateway credentials",
        ));
    }
    if c.authorization_permit.is_some() {
        return Err(Problem(
            400,
            "authority_rejected",
            "context provider cannot receive an authorization permit",
        ));
    }
    if c.deadline <= Utc::now().timestamp_millis() {
        return Err(Problem(
            408,
            "deadline_expired",
            "command deadline has expired",
        ));
    }
    if c.input_hash.len() != 64
        || !c
            .input_hash
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err(Problem(
            400,
            "invalid_input_hash",
            "input hash must be lowercase sha256",
        ));
    }
    let path = workspace
        .join(".llm_kg/rpc_operations")
        .join(format!("{}.json", sha256(&c.idempotency_key)));
    let _guard = storage::lock(&path.with_extension("lock"), false).map_err(|_| {
        Problem(
            409,
            "operation_in_progress",
            "idempotent operation is already running",
        )
    })?;
    let local;
    let receipts = if let Some(s) = service {
        &s.receipts
    } else {
        local = ledger::Receipts::new(workspace).map_err(|_| INVALID)?;
        &local
    };
    let stored = receipts.get(&path).map_err(|_| INVALID)?;
    let replayed = stored.is_some();
    let output = if let Some(receipt) = stored {
        if receipt["input_hash"] != c.input_hash {
            return Err(Problem(
                409,
                "idempotency_conflict",
                "idempotency key is bound to another input hash",
            ));
        }
        receipt
            .pointer("/response/reply/output")
            .ok_or(INVALID)?
            .clone()
    } else {
        let objective = if c.input.is_object() {
            &c.input["objective"]
        } else {
            &c.input
        };
        let q = objective
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| objective.to_string());
        let live = service.map(|s| &s.live).unwrap_or(&LIVE);
        json!(live.context(&q, workspace, 5).map_err(|_| INVALID)?)
    };
    let response = json!({
        "protocol_version": "3.5",
        "protocol_schema_hash": SCHEMA_HASH,
        "engine": "llm-kg",
        "replayed": replayed,
        "reply": {
            "protocol_version": "3.5",
            "command_id": c.command_id,
            "input_hash": c.input_hash,
            "lease_token": c.lease_token,
            "output": output,
            "usage": null,
            "metadata": {"transport": "http", "engine": "llm-kg"}
        }
    });
    if !replayed {
        receipts
            .save(
                &path,
                &json!({"input_hash": c.input_hash, "response": response}),
            )
            .map_err(|_| INVALID)?
    }
    Ok(response)
}

struct Service {
    grant: Grant,
    receipts: ledger::Receipts,
    live: retrieval::LiveIndex,
}
async fn handle(
    State(services): State<Arc<Vec<Arc<Service>>>>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let header = request
        .headers()
        .get("authorization")
        .map(|h| h.as_bytes())
        .unwrap_or_default();
    let s = services
        .iter()
        .find(|s| s.grant.matches(header))
        .cloned()
        .ok_or(Problem(401, "unauthorized", "valid bearer token required"))?;
    match (request.method(), request.uri().path()) {
        (&Method::GET, "/healthz") => Ok(Json(json!({
            "status": "ready",
            "engine": "llm-kg",
            "action_authority": false,
            "protocol_schema_hash": SCHEMA_HASH,
            "supported_protocol_versions": ["3.5"]
        }))),
        (&Method::POST, "/v3.5/invoke") => {
            if s.grant.role == Role::Health {
                return Err(Problem(403, "forbidden", "context access required"));
            }
            let length = request
                .headers()
                .get("content-length")
                .and_then(|v| v.to_str().ok()?.parse::<usize>().ok())
                .unwrap_or(0);
            if !(1..=MAX_BYTES).contains(&length) {
                return Err(SIZE);
            }
            let bytes = axum::body::to_bytes(request.into_body(), MAX_BYTES)
                .await
                .map_err(|_| SIZE)?;
            let data = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
            tokio::task::spawn_blocking(move || {
                invoke_inner(data, &s.grant.root, Some(&s)).map(Json)
            })
            .await
            .map_err(|_| INVALID)?
        }
        _ => Err(Problem(404, "not_found", "route not found")),
    }
}

pub async fn serve(host: &str, port: u16, workspace: PathBuf, token: &str) -> Result<()> {
    ensure!(host == "127.0.0.1", "engine RPC must bind to 127.0.0.1");

    let listener = tokio::net::TcpListener::bind((host, port)).await?;
    let workspace = settings::expand(workspace);
    let mut services = Vec::new();
    for grant in access::grants(workspace, token)? {
        services.push(Arc::new(Service {
            receipts: ledger::Receipts::new(&grant.root)?,
            grant,
            live: Default::default(),
        }));
    }
    let app = Router::new()
        .fallback(handle)
        .with_state(Arc::new(services));
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
