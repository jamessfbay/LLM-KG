//! MCP stdio transport. A process is bound to a single workspace and agent.
use super::*;
use access::Role;
use std::io::{BufRead, Read, Write};

const VERSION: &str = "2025-11-25";
struct Session {
    store: Store,
    agent: String,
    writer: bool,
}
impl Session {
    fn tools(&self) -> Vec<Value> {
        let text = json!({"type":"string","minLength":1,"maxLength":65536});
        let mut list = vec![];
        let mut add = |name: &str, description: &str, props: Value, required: &[&str]| {
            list.push(json!({"name":name,"description":description,"inputSchema":{"type":"object","additionalProperties":false,"properties":props,"required":required}}))
        };
        add(
            "context",
            "Get evidence-bound facts. Optional timestamps use RFC3339.",
            json!({"question":text,"valid_at":text,"known_at":text}),
            &["question"],
        );
        add("conflicts", "List competing active values", json!({}), &[]);
        add(
            "recall",
            "Retrieve agent observations",
            json!({"question":text}),
            &["question"],
        );
        add("reflect", "Read advisory patterns", json!({}), &[]);
        if self.writer {
            add(
                "remember",
                "Retain an observation",
                json!({"text":text,"outcome":{"type":"string","enum":["note","success","failure"]}}),
                &["text"],
            );
            add(
                "forget",
                "Delete an agent observation",
                json!({"id":text}),
                &["id"],
            );
        }
        list
    }
    fn call(&self, params: &Value) -> Result<Value> {
        let name = string(&params["name"]);
        let schema = self
            .tools()
            .into_iter()
            .find(|v| v["name"] == name)
            .context("Unknown tool")?;
        let empty = json!({});
        let args = params.get("arguments").unwrap_or(&empty);
        for (key, v) in args.as_object().context("Invalid arguments")? {
            ensure!(
                schema["inputSchema"]["properties"].get(key).is_some()
                    && !string(v).trim().is_empty()
                    && string(v).len() <= 65536,
                "Invalid tool input"
            );
        }
        for key in strings(&schema["inputSchema"]["required"]) {
            ensure!(args.get(key).is_some(), "Missing argument")
        }
        let q = string(&args["question"]);
        let s = &self.store;
        let agent = &self.agent;
        Ok(match name {
            "context" if args.get("known_at").is_some() || args.get("valid_at").is_some() => {
                let valid = args
                    .get("valid_at")
                    .map(|t| string(t).parse())
                    .transpose()?
                    .unwrap_or_else(Utc::now);
                let known = args
                    .get("known_at")
                    .map(|t| string(t).parse())
                    .transpose()?;
                json!(s.context_at(q, 5, valid, known)?)
            }
            "context" => json!(build_context_bundle(q, &s.0, 5)?),
            "conflicts" => json!(s.conflicts(Utc::now())?),
            "recall" => json!(s.recall(agent, q, 5)?),
            "reflect" => s.reflections(agent)?,
            "remember" if self.writer => {
                json!({"id":s.remember(agent,string(&args["text"]),args.get("outcome").map(string).unwrap_or("note"))?})
            }
            "forget" if self.writer => json!({"deleted":s.forget(agent,string(&args["id"]))?}),
            _ => bail!("Unknown tool"),
        })
    }
}
fn error(id: &Value, code: i32, msg: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg}})
}
fn serve(session: Session, mut input: impl BufRead, mut output: impl Write) -> Result<()> {
    let mut initialized = false;
    loop {
        let mut buf = vec![];
        if input.by_ref().take(1_048_577).read_until(b'\n', &mut buf)? == 0 {
            break;
        }
        ensure!(buf.len() <= 1_048_576, "Frame too large");
        let req = serde_json::from_slice::<Value>(&buf);
        let reply = match req {
            Err(_) => error(&Value::Null, -32700, "Parse error"),
            Ok(r)
                if r["jsonrpc"] != "2.0"
                    || !r["method"].is_string()
                    || r.get("id")
                        .is_some_and(|v| !v.is_string() && !v.is_number()) =>
            {
                error(&Value::Null, -32600, "Invalid request")
            }
            Ok(r) if r.get("id").is_none() => continue,
            Ok(r) => {
                let id = &r["id"];
                let p = &r["params"];
                let result = match string(&r["method"]) {
                    "initialize" => {
                        initialized = true;
                        let version = match string(&p["protocolVersion"]) {
                            v @ ("2025-06-18" | "2025-03-26" | "2024-11-05") => v,
                            _ => VERSION,
                        };
                        json!({"protocolVersion":version,"capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"llm-kg","version":env!("CARGO_PKG_VERSION")}})
                    }
                    "ping" => json!({}),
                    _ if !initialized => {
                        writeln!(output, "{}", error(id, -32600, "Initialize first"))?;
                        output.flush()?;
                        continue;
                    }
                    "tools/list" => json!({"tools":session.tools()}),
                    "tools/call" => match session.call(p) {
                        Ok(v) => {
                            json!({"content":[{"type":"text","text":v.to_string()}],"isError":false})
                        }
                        Err(_) => {
                            json!({"content":[{"type":"text","text":"Tool denied, invalid input or data unavailable"}],"isError":true})
                        }
                    },
                    _ => {
                        writeln!(output, "{}", error(id, -32601, "Method not found"))?;
                        output.flush()?;
                        continue;
                    }
                };
                json!({"jsonrpc":"2.0","id":id,"result":result})
            }
        };
        writeln!(output, "{reply}")?;
        output.flush()?;
    }
    Ok(())
}
pub fn run(root: PathBuf, agent: String, write: bool) -> Result<()> {
    let root = if std::env::var_os("LLM_KG_TENANTS").is_some() {
        let token = format!("Bearer {}", std::env::var("LLM_KG_MCP_TOKEN")?);
        let grant = access::grants(root, "")?
            .into_iter()
            .find(|g| g.matches(token.as_bytes()))
            .context("Unauthorized")?;
        ensure!(
            grant.role != Role::Health && (!write || grant.role == Role::Writer),
            "Forbidden"
        );
        grant.root
    } else {
        root
    };
    serve(
        Session {
            store: Store(root),
            agent,
            writer: write,
        },
        std::io::stdin().lock(),
        std::io::stdout().lock(),
    )
}
