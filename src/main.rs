use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use llm_kg::*;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

type Time = chrono::DateTime<chrono::Utc>;
#[derive(Parser)]
#[command(name = "llm-kg", version, about = "Evidence-governed knowledge graph")]
struct Cli {
    #[arg(long, global = true)]
    workspace: Option<PathBuf>,
    #[arg(long, global = true)]
    json: bool,
    #[arg(long, global = true)]
    event_stream: bool,
    #[arg(long, global = true)]
    runtime_context: Option<PathBuf>,
    #[arg(long, global = true)]
    idempotency_key: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct Target {
    #[arg(value_parser=["claim","relation","entity","evidence","wiki_page"])]
    target_type: String,
    target_id: String,
}

#[derive(Args)]
struct Export {
    id: String,
    #[arg(long,default_value="llm-kee",value_parser=["llm-kee"])]
    format: String,
}

#[derive(Subcommand)]
enum Command {
    /// Capture the initial knowledge-time checkpoint.
    TimelineInit,
    /// Report competing values for active single-valued predicates.
    Conflicts {
        #[arg(long)]
        valid_at: Option<Time>,
    },
    /// Explore local passages and graph communities with reranking.
    Search {
        question: String,
        #[arg(long,default_value="auto",value_parser=["local","basic","global","hybrid","auto"])]
        mode: String,
        #[arg(long, default_value_t = 5)]
        top_k: usize,
    },
    /// Cluster evidence-backed facts.
    Communities,
    /// Rank a local JSON array of report passages. Does not ingest or verify them.
    ReportSearch {
        path: PathBuf,
        question: String,
        #[arg(long, default_value_t = 5)]
        top_k: usize,
    },
    /// Write a new standalone interactive HTML atlas.
    Graph {
        #[arg(long)]
        output: PathBuf,
    },
    /// Retain an agent observation and refresh advisory patterns.
    Remember {
        agent: String,
        text: String,
        #[arg(long,default_value="note",value_parser=["note","success","failure"])]
        outcome: String,
    },
    /// Search one agent's observations.
    Recall {
        agent: String,
        question: String,
        #[arg(long, default_value_t = 5)]
        top_k: usize,
    },
    /// Remove one observation and refresh patterns.
    Forget { agent: String, id: String },
    /// List recurring observations and outcomes.
    Reflect { agent: String },
    /// Index a JPEG or PNG image.
    ImageAdd { path: PathBuf },
    /// Find images with similar colors and layout.
    ImageSearch {
        path: PathBuf,
        #[arg(long, default_value_t = 5)]
        top_k: usize,
    },
    /// Serve MCP tools via stdin/stdout. Read-only by default.
    Mcp {
        #[arg(long, default_value = "default")]
        agent: String,
        #[arg(long)]
        write: bool,
    },

    /// Find matching claims and other values across verified document sources.
    Corroborate { claim_id: String },
    /// Export traces, audit events and receipts to a new directory.
    ExportHistory { destination: PathBuf },
    /// Build or refresh the local search index.
    Index,
    /// Import TXT, Markdown, DOCX, PDF or CLAW JSON.
    Ingest { path: PathBuf },
    /// Search and record an evidence-linked answer.
    Query {
        question: String,
        #[arg(long)]
        top_k: Option<usize>,
        #[arg(long,value_parser=["local","basic"])]
        mode: Option<String>,
    },
    /// Build governed context without generating an answer.
    Context {
        question: String,
        #[arg(long)]
        valid_at: Option<Time>,
        #[arg(long)]
        known_at: Option<Time>,
        #[arg(long, default_value_t = 5)]
        top_k: usize,
    },
    /// Request advisory model reviews of existing claim/evidence pairs.
    CrossValidate {
        #[arg(long)]
        providers: Option<String>,
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Check wiki links and graph references.
    Lint,
    /// Report workspace counts and extraction quality.
    Stats,
    /// Check the evidence and references of a record.
    Verify(Target),
    /// Follow evidence paths or inspect a query trace.
    Trace {
        #[arg(value_parser=["claim","relation","entity","evidence","query"])]
        target_type: String,
        target_id: String,
    },
    /// List and export reasoning traces.
    Traces {
        #[command(subcommand)]
        action: Traces,
    },
    /// Draft a change for LLM-KEE review.
    Propose {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        change: PathBuf,
    },
    /// Export a proposal to LLM-KEE.
    ExportProposal(Export),
    /// Apply an approved update plan.
    ApplyPlan { plan_json: PathBuf },
    /// Migrate or inspect PostgreSQL and pgvector.
    Db {
        #[arg(value_parser=["init","migrate","status","backfill"])]
        db_command: String,
    },
}

#[derive(Subcommand)]
enum Traces {
    List,
    Export(Export),
}

fn read(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

fn ids<T: Record>(rows: &[T]) -> Vec<&str> {
    rows.iter().map(Record::id).collect()
}

fn trace_refs(t: &ReasoningTrace) -> (Value, bool) {
    (
        json!({
            "trace_id": t.id,
            "claim_ids": t.used_claim_ids,
            "evidence_ids": t.used_evidence_ids,
            "relation_ids": t.used_relation_ids
        }),
        !t.used_claim_ids.is_empty() && !t.used_evidence_ids.is_empty(),
    )
}

impl Command {
    fn execute(&self, s: &Settings, cmd: &Value) -> Result<(Value, bool)> {
        match self {
            Self::Ingest { path } => {
                let r = s.ingest_source(path)?;
                let success = r.ingest_status != "empty_import"
                    && !r.claims.is_empty()
                    && !r.evidence.is_empty();
                Ok((
                    json!({
                        "ingest_status": r.ingest_status,
                        "request_id": r.request_id.unwrap_or_default(),
                        "document_ids": [r.document.id],
                        "claim_ids": ids(&r.claims),
                        "entity_ids": ids(&r.entities),
                        "relation_ids": ids(&r.relations),
                        "evidence_ids": ids(&r.evidence)
                    }),
                    success,
                ))
            }
            Self::Query {
                question,
                top_k,
                mode,
            } => {
                let r = s.query_runtime(
                    question,
                    top_k.unwrap_or(s.top_k),
                    mode.as_deref().unwrap_or(&s.query_default_mode),
                    true,
                    cmd,
                )?;
                match r.trace_id {
                    Some(id) => Ok(trace_refs(&s.trace_query(&id)?)),
                    None => Ok((
                        json!({"trace_id": "", "claim_ids": [], "relation_ids": [], "evidence_ids": []}),
                        false,
                    )),
                }
            }
            Self::Verify(t) => {
                let r = s.verify_object(&t.target_type, &t.target_id)?;
                Ok((
                    json!({
                        "target_id": t.target_id,
                        "valid": r.valid,
                        "evidence_ids": ids(&r.evidence)
                    }),
                    r.valid && !r.evidence.is_empty(),
                ))
            }
            Self::Trace {
                target_type,
                target_id,
            } if target_type == "query" => Ok(trace_refs(&s.trace_query(target_id)?)),
            Self::Trace {
                target_type,
                target_id,
            } => {
                let r = s.trace_object(target_type, target_id)?;
                Ok((
                    json!({
                        "target_id": target_id,
                        "node_ids": r.nodes.iter().map(|n|&n.id).collect::<Vec<_>>(),
                        "gap_count": r.gaps.len()
                    }),
                    !r.nodes.is_empty() && r.gaps.is_empty(),
                ))
            }
            Self::Traces {
                action: Traces::Export(e),
            } => {
                s.export_reasoning_trace(&e.id)?;
                Ok((json!({"trace_id": e.id, "signal_ids": []}), true))
            }
            _ => bail!(
                "Runtime event streaming is not supported for command: {}",
                self.name()
            ),
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Ingest { .. } => "ingest",
            Self::Query { .. } => "query",
            Self::Verify(_) => "verify",
            Self::Trace { .. } => "trace",
            Self::Traces { .. } => "traces",
            Self::TimelineInit => "timeline-init",
            Self::Conflicts { .. } => "conflicts",
            Self::Search { .. } => "search",
            Self::ReportSearch { .. } => "report-search",
            Self::Communities => "communities",
            Self::Graph { .. } => "graph",
            Self::Remember { .. } => "remember",
            Self::Recall { .. } => "recall",
            Self::Forget { .. } => "forget",
            Self::Reflect { .. } => "reflect",
            Self::ImageAdd { .. } => "image-add",
            Self::ImageSearch { .. } => "image-search",
            Self::Mcp { .. } => "mcp",
            Self::Context { .. } => "context",
            Self::Lint => "lint",
            Self::Stats => "stats",
            Self::Db { .. } => "db",
            Self::Corroborate { .. } => "corroborate",
            Self::ExportHistory { .. } => "export-history",
            Self::Index => "index",
            Self::ApplyPlan { .. } => "apply-plan",
            Self::CrossValidate { .. } => "cross-validate",
            Self::Propose { .. } => "propose",
            Self::ExportProposal(_) => "export-proposal",
        }
    }
}

fn print_json(v: &impl serde::Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

fn run(cli: Cli) -> Result<u8> {
    let s = Settings::from_env(cli.workspace)?;
    if cli.event_stream {
        return runtime::run(
            &s.workspace,
            cli.runtime_context
                .as_deref()
                .context("--runtime-context is required with --event-stream")?,
            cli.idempotency_key.as_deref(),
            cli.command.name(),
            |cmd| cli.command.execute(&s, cmd),
        );
    }
    macro_rules! show{($v:expr,$body:block)=>{if cli.json{print_json(&$v)?}else $body}}
    match cli.command {
        Command::TimelineInit => print_json(&s.store().begin_history()?)?,
        Command::Conflicts { valid_at } => print_json(
            &s.store()
                .conflicts(valid_at.unwrap_or_else(chrono::Utc::now))?,
        )?,
        Command::Search {
            question,
            mode,
            top_k,
        } => print_json(&s.search(&question, &mode, top_k)?)?,
        Command::Communities => print_json(&s.store().communities()?)?,
        Command::ReportSearch {
            path,
            question,
            top_k,
        } => {
            let rows: Vec<ReportPassage> = serde_json::from_slice(&fs::read(path)?)?;
            let index = ReportIndex::new(&rows)?;
            print_json(&json!({"passage_ids":index.search(&question, top_k), "verified":false}))?;
        }
        Command::Graph { output } => {
            s.store().export_graph(&output)?;
            print_json(&json!({"output":output}))?
        }
        Command::Remember {
            agent,
            text,
            outcome,
        } => print_json(&json!({"id":s.store().remember(&agent,&text,&outcome)?}))?,
        Command::Recall {
            agent,
            question,
            top_k,
        } => print_json(&s.store().recall(&agent, &question, top_k)?)?,
        Command::Forget { agent, id } => {
            print_json(&json!({"deleted":s.store().forget(&agent,&id)?}))?
        }
        Command::Reflect { agent } => print_json(&s.store().reflections(&agent)?)?,
        Command::ImageAdd { path } => print_json(&json!({"id":s.store().image_add(&path)?}))?,
        Command::ImageSearch { path, top_k } => print_json(&s.store().image_search(&path, top_k)?)?,
        Command::Mcp { agent, write } => mcp::run(s.workspace, agent, write)?,

        Command::Corroborate { claim_id } => print_json(&s.corroborate(&claim_id)?)?,
        Command::ExportHistory { destination } => {
            s.store().export_history(&destination)?;
            print_json(&json!({"exported":destination}))?;
        }
        Command::Index => {
            s.store().refresh_index()?;
            print_json(&json!({"indexed":true}))?;
        }
        Command::Ingest { path } => {
            let r = s.ingest_source(&path)?;
            show!(r, {
                println!(
                    "Ingested {}: {} claims, {} entities, {} relations\nWiki page: {}",
                    r.document.title,
                    r.claims.len(),
                    r.entities.len(),
                    r.relations.len(),
                    r.wiki_page.path
                )
            });
        }
        Command::Query {
            question,
            top_k,
            mode,
        } => {
            let r = s.query_knowledge(
                &question,
                top_k.unwrap_or(s.top_k),
                mode.as_deref().unwrap_or(&s.query_default_mode),
                true,
            )?;
            show!(r, {
                println!("{}\n", r.answer);
                for h in r.hits {
                    println!(
                        "- [{}:{}] score={} {} {}\n  {}",
                        h.kind,
                        h.id,
                        h.score,
                        h.title.unwrap_or_default(),
                        h.path.unwrap_or_default(),
                        h.text
                    )
                }
            });
        }
        Command::Context {
            question,
            top_k,
            valid_at,
            known_at,
        } => {
            let r = if valid_at.is_some() || known_at.is_some() {
                s.store().context_at(
                    &question,
                    top_k,
                    valid_at.unwrap_or_else(chrono::Utc::now),
                    known_at,
                )?
            } else {
                build_context_bundle(&question, &s.workspace, top_k)?
            };
            show!(r, {
                println!(
                    "Context facts: {}; unknowns: {}",
                    r.facts.len(),
                    r.unknowns.len()
                )
            });
        }
        Command::Db { db_command } => {
            let Some(db) = s.database() else {
                println!("LLM_KG_DATABASE_URL or [database].url is required for db commands.");
                return Ok(2);
            };
            if db_command == "backfill" {
                print_json(&json!({"embedded":db.backfill(&s)?}))?;
            } else if db_command == "status" {
                let r = db.status()?;
                show!(r, {
                    for (key, label) in [
                        ("database", "Database"),
                        ("user", "User"),
                        ("migrated", "Migrated"),
                        ("pgvector", "pgvector"),
                        ("documents", "Documents"),
                        ("embeddings", "Embeddings"),
                        ("audit_events", "Audit events"),
                        ("proposals", "Proposals"),
                        ("reasoning_traces", "Reasoning traces"),
                    ] {
                        println!("{label}: {}", display(r.get(key).unwrap_or(&json!(0))))
                    }
                })
            } else {
                db.migrate(&s.workspace.join("migrations"))?;
                println!("Database migrations applied.")
            }
        }
        Command::Verify(t) => {
            let r = s.verify_object(&t.target_type, &t.target_id)?;
            show!(r, {
                println!(
                    "Verification for {}:{}\nvalid: {}",
                    r.target_type,
                    r.target_id,
                    if r.valid { "True" } else { "False" }
                );
                if let Some(state) = r.review_state {
                    println!("review_state: {state}")
                }
                if let Some(n) = r.confidence {
                    println!("confidence: {n}")
                }
                if !r.evidence.is_empty() {
                    println!("evidence: {}", ids(&r.evidence).join(", "))
                }
                print_issues(&r.issues)
            });
        }
        Command::Trace {
            target_type,
            target_id,
        } if target_type == "query" => {
            let r = s.trace_query(&target_id)?;
            show!(r, {
                println!(
                    "Query trace {}\nmode: {}\nconfidence: {}\n{}\n\n{}",
                    r.id, r.mode, r.confidence, r.question, r.answer
                );
                for (label, ids) in [
                    ("claims", r.used_claim_ids),
                    ("relations", r.used_relation_ids),
                    ("evidence", r.used_evidence_ids),
                ] {
                    if !ids.is_empty() {
                        println!("{label}: {}", ids.join(", "))
                    }
                }
            });
        }
        Command::Trace {
            target_type,
            target_id,
        } => {
            let r = s.trace_object(&target_type, &target_id)?;
            show!(r, {
                println!("Trace for {target_type}:{target_id}");
                for n in r.nodes {
                    println!("- {}:{} {}", n.kind, n.id, n.title.unwrap_or_default());
                    if let Some(t) = n.text {
                        println!("  {}", t.chars().take(240).collect::<String>())
                    }
                }
                print_issues(&r.gaps)
            });
        }
        Command::Traces {
            action: Traces::List,
        } => {
            let r = s.list_reasoning_traces()?;
            show!(r, {
                for t in r {
                    println!(
                        "{} {} confidence={} {}",
                        t.id, t.mode, t.confidence, t.question
                    )
                }
            });
        }
        Command::Traces {
            action: Traces::Export(e),
        } => print_json(&s.export_reasoning_trace(&e.id)?)?,
        Command::Propose { target, change } => {
            let r = s.create_proposal(&target.target_type, &target.target_id, read(&change)?)?;
            show!(r, {
                println!(
                    "Created proposal {} for {} {}",
                    r.id, r.target_type, target.target_id
                )
            });
        }
        Command::ExportProposal(e) => print_json(&s.export_proposal(&e.id)?)?,
        Command::ApplyPlan { plan_json } => {
            let r = s.apply_update_plan(&read(&plan_json)?)?;
            show!(r, { println!("{}", r.message) });
        }
        Command::Lint => {
            let issues = s.lint_workspace()?;
            show!(issues, {
                if issues.is_empty() {
                    println!("No lint issues found.")
                }
                for i in &issues {
                    let path = i
                        .path
                        .as_ref()
                        .map(|p| format!(" ({p})"))
                        .unwrap_or_default();
                    println!(
                        "{} {}{path}: {}",
                        i.severity.to_uppercase(),
                        i.code,
                        i.message
                    )
                }
            });
            return Ok(u8::from(issues.iter().any(|i| i.severity == "error")));
        }
        Command::Stats => {
            let r = s.stats()?;
            show!(r, {
                println!("Wiki pages: {}", r["wiki_pages"]);
                for (key, v) in r["graph_records"].as_object().unwrap() {
                    println!("{key}: {v}")
                }
                println!("Extraction quality:");
                for (key, v) in r["extraction_quality"].as_object().unwrap() {
                    println!("  {key}: {}", display(v))
                }
            });
        }
        Command::CrossValidate {
            providers,
            limit,
            output,
        } => {
            let r = s.cross_validate_claims(providers.as_deref(), limit, output.as_deref())?;
            show!(r, {
                println!(
                    "Cross-validation run: {}\nclaims: {}\nproviders: {}",
                    r.id,
                    r.claim_count,
                    r.providers.join(", ")
                );
                for v in r.results {
                    if let Some(e) = v.error {
                        println!("- {}: ERROR {e}", v.provider);
                        continue;
                    }
                    let count = |key: &str| v.summary.get(key).and_then(Value::as_u64).unwrap_or(0);
                    println!(
                        "- {} ({}): supported={} partial={} unsupported={} citation_issues={}",
                        v.provider,
                        v.model.unwrap_or_default(),
                        count("supported_count"),
                        count("partial_count"),
                        count("unsupported_count"),
                        count("citation_problem_count")
                    )
                }
                let mut counts = BTreeMap::new();
                for item in r.consensus {
                    *counts.entry(item.verdict).or_insert(0) += 1
                }
                if !counts.is_empty() {
                    println!(
                        "consensus: {}",
                        counts
                            .into_iter()
                            .map(|(k, v)| format!("{k}={v}"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }
            });
        }
    }
    Ok(0)
}

fn print_issues(issues: &[VerificationIssue]) {
    for i in issues {
        println!("{} {}: {}", i.severity.to_uppercase(), i.code, i.message)
    }
}

fn display(v: &Value) -> String {
    v.as_str()
        .map(str::to_string)
        .unwrap_or_else(|| v.to_string())
}

fn entry() -> Result<u8> {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|a| a == "--internal-pdf-page") {
        let page = args
            .next()
            .and_then(|s| s.to_str()?.parse().ok())
            .context("Missing page")?;
        readers::pdf_worker(page)?;
        return Ok(0);
    }
    readers::register_pdf_worker()?;
    run(Cli::parse())
}

fn main() -> ExitCode {
    match entry() {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("Error: {e:#}");
            ExitCode::FAILURE
        }
    }
}
