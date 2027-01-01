# LLM-KG (knowledge graph)

[Performance comparison](#performance-comparison) · [Install](#install) · [CLI](#cli) · [Agent tools](docs/advanced.md)

When used with NOX, LLM-KG is a context provider only. The `context` command
emits `context-bundle/2.0` from governed, immutable evidence and never promotes
a generated answer to a fact.

LLM-KG is a persistent reasoning layer for AI agents. It turns raw documents into an inspectable LLM Wiki, then compiles that wiki into a lightweight knowledge graph made of claims, evidence, entities, and typed relations.

The goal is not just to summarize documents. The goal is to make knowledge reusable, traceable, and computable across future agent workflows.

```text
TXT/MD/DOCX/PDF source
  -> Markdown wiki pages
  -> evidence-backed claims
  -> entities and typed relations
  -> PostgreSQL + pgvector retrieval store
  -> basic/local query, reasoning traces, lint, and governed updates
```

## System Architecture

![LLM-KG system architecture](docs/system-architecture.svg)

## Problem

Traditional RAG is query-time synthesis: every question searches raw chunks and asks an LLM to assemble an answer from scratch. That works for quick lookup, but it has weak memory. Important facts, contradictions, entity relationships, and reasoning paths are repeatedly rediscovered instead of becoming durable product knowledge.

LLM Wiki improves this by compiling new sources into maintained Markdown pages at ingest time. The limitation is that wiki links are usually weak: `[[SB 330]] affects [[Housing Project]]` is readable, but it does not tell a system what kind of effect exists, which evidence supports it, whether the claim is active, or how confident the system should be.

LLM-KG adds the next layer: every useful source can become structured claims, evidence quotes, entities, and typed relations. This makes the knowledge base both human-readable and machine-reasonable.

## How LLM-KG Differs From GraphRAG

LLM-KG is not another GraphRAG clone. GraphRAG builds graph indexes to improve retrieval. LLM-KG builds an evidence-governed knowledge system for persistent reasoning, with a built-in Wiki compilation layer and auditable update boundaries.

```text
GraphRAG improves retrieval.
LLM-KG governs reasoning.
```

In this repository, GraphRAG-like retrieval is one layer: chunking, entity/relation/claim extraction, embeddings, and basic/local search. The differentiating layer is evidence governance:

- No evidence, no claim.
- No source trace, no relation.
- No unreviewed correction directly mutates governed knowledge.
- Corrections, conflicts, and outdated claims become proposal drafts.
- Approved update plans can be applied through a narrow, auditable boundary.
- Query answers can be persisted as reasoning traces for review and reuse.

## Why Build This

AI agents need durable context. They should not re-read the same PDFs, staff reports, policies, meeting notes, or project files every time a user asks a related question. LLM-KG gives agents a local memory artifact that can compound over time:

- Raw sources remain immutable as the source of truth.
- Wiki pages make knowledge readable and maintainable.
- Claims make facts explicit and reviewable.
- Evidence keeps answers grounded in source material.
- Entities and relations make dependency paths computable.
- Lint checks keep the knowledge base healthy as it grows.
- Audit events and review states make knowledge changes governable.

The system keeps Markdown and JSONL exports for inspection, while PostgreSQL+pgvector provides the primary retrieval and structured storage backend when configured.

## Product Examples

### Housing Intelligence

A city planning team, real estate analyst, or permitting agent can ingest zoning codes, staff reports, public comments, application packets, and policy memos. LLM-KG can turn them into a graph such as:

```text
Project A
  -> located_on -> Parcel X
  -> submitted_to -> Palo Alto Planning Department
  -> governed_by -> Zoning Code Section Y
  -> affected_by -> SB 330
  -> missing -> Traffic Study
  -> has_risk -> Incomplete Filing Risk
  -> supported_by -> Staff Report 2025-03-12
```

Example questions:

- "Which policies affect this housing project?"
- "What evidence supports the incomplete filing risk?"
- "Which city documents mention traffic study requirements?"
- "What changed between the March and May staff reports?"

### Legal and Policy Research

Teams can ingest statutes, guidance, memos, contracts, or policy updates. Instead of only retrieving paragraphs, the system can track which rule constrains which activity, which claim is outdated, and which source supports each answer.

Example questions:

- "Which active claims support this compliance conclusion?"
- "Where do two sources contradict each other?"
- "Which obligations apply to this project type?"

### Agent Memory for Complex Workflows

An internal agent can use LLM-KG as long-term memory for product, research, operations, or due diligence workflows. Good answers can later be written back as synthesis pages or graph records, turning one-off analysis into reusable knowledge.

## Current Capabilities

This repository implements the local evidence-governed knowledge graph runtime:

- Source readers for `.txt`, `.md`, `.docx`, and `.pdf`.
- Rust types with Serde validation for documents, text units, wiki pages, claims, evidence, entities, relations, embeddings, query hits, and lint issues.
- Deterministic `mock` LLM provider for offline development and tests.
- Optional OpenAI provider for wiki generation, strict structured extraction, and answers.
- Optional OpenAI Vision OCR fallback for PDF pages where native text extraction fails or times out.
- Optional Gemini/xAI cross-validation for claim-to-evidence support checks.
- Deterministic `mock` embedding provider and optional OpenAI embeddings.
- PostgreSQL+pgvector storage for text units, graph records, and embeddings.
- Evidence governance fields for claims, evidence, entities, relations, and wiki pages.
- Strict ingest governance that turns claims without evidence and invalid relations into proposals instead of active graph records.
- Generic ontology validation for common entity types and relation predicates.
- Source, entity, concept, synthesis, and comparison wiki compilation where extracted knowledge supports it.
- Reasoning traces for query answers, including used claims, relations, evidence, hits, confidence, and answer output.
- Verification, trace, proposal, reasoning trace, and approved apply-plan commands.
- Markdown wiki output in `wiki/`.
- JSONL graph output in `graph_store/`.
- CLI commands for ingest, query, lint, stats, and database migration/status.

Use `llm-kg search` for local, global or hybrid exploration with reranking. See [history, conflicts and agent tools](docs/advanced.md) for bitemporal context, community detection, the offline graph viewer, image similarity, MCP, agent memory and tenant access.

The default LLM provider is deterministic `mock`, so the project can run offline. Set `LLM_KG_PROVIDER=openai` and `OPENAI_API_KEY` to use OpenAI.

OpenAI extraction uses Structured Outputs for claims, evidence, entities, and relations. Malformed OpenAI extraction responses fail clearly by default; set `LLM_KG_OPENAI_FALLBACK_TO_MOCK=true` only when you explicitly want deterministic mock fallback for local experiments.

## Mixed report retrieval

For one local report, pass an array of passages with unique source IDs, text and
an optional column header for table rows. Use the original row and note IDs for
follow-up evidence inspection. No model, database ingestion or approval is involved.

```sh
llm-kg report-search examples/report-passages.json "What changed in services revenue in 2025?" --top-k 3
```

The opt-in command blends lexical rankings with and without headers. With at
least three slots it can reserve one for a matching source of the other type.
Results are candidate IDs, never verified facts. For narrative-only search keep
using the existing search path. Library callers can reuse `ReportIndex`.

For numeric questions only, the experimental `numeric_report` example reads
one JSON array per line: `[question, passages]`. It returns both the baseline
and a same-size shortlist (at most five IDs), prioritizing passages with
numbers from a second, deeper lookup. This can displace notes about units,
definitions or exceptions. Check those separately before using any value.
It does not change the default ranking.

```sh
echo '["Revenue?",[{"id":"r1","text":"Revenue 12","header":"2025"}]]' | cargo run --locked --quiet --example numeric_report
```

### Development-only FinQA evidence batch

```sh
cargo build --locked --release --example dev_evidence_batch
echo '{"question":"Revenue?","pre_text":["USD millions"],"post_text":[],"table":[["2025"],["Revenue","12"]]}' | target/release/examples/dev_evidence_batch
```

Send one JSON object per stdin line with exactly the four fields shown (all
text and cells are strings). One process runs numeric ranking and evidence
probing in order. Each stdout line is the unwrapped `kg-evidence-probe`
observation (`ranked`, `group`, `table_rows`, `ratio`, `gaps`, `options`), before
NOX routing. Invalid input, including labels, stops the batch with a nonzero
exit and a diagnostic on stderr. With both original release CLIs already
present, run `python3 tests/test_dev_evidence_batch.py` to check parity.

### Experimental table context

`cargo run --locked --example report_context` accepts one JSON object per
line and returns a JSON array of candidate IDs. Supply one page per request.

```json
{"prose_ids":["units","a","b","c"],"tables":[{"header_id":"h","row_ids":["r"],"lead_in_id":"units"}],"ranked":["r","h","a","b","c"]}
```

This yields `["r","h","a","b","units"]`. The parser must supply the linked
lead-in or omit it when unknown. Only fifth-ranked prose is replaceable,
and only when data rows from exactly one table matched. IDs must be unique
within the page. The example validates references, not semantic relevance.
It is not enabled by default: recovering context can displace a required
narrative passage. Use only for offline comparisons.

## Performance comparison

**LLM-KG returned the same five passages in the same order as LightRAG, EdgeQuake and Microsoft GraphRAG on all 240 questions** when the four adapters used identical precomputed vectors. LLM-KG's median cosine lookup took **0.0504 ms**.

The December 28, 2026 run used an Apple M1 Pro and 80 questions each from LongMemEval Oracle, TopoGraphRAG-Bench OCR pages and GraphRAG-Bench medical passages. The three candidate pools contained 208, 359 and 583 records respectively. Each adapter ran three timed passes after warmup, for 7,200 sequential lookups across ten configurations. Quality scores use the first measured pass.

### Vector lookup

| Retrieval component | Recall@5 | Median (ms) | P95 (ms) | Median time relative to LLM-KG |
|---|---:|---:|---:|---:|
| LLM-KG · Rust exact cosine | 80.84% | 0.0504 | 0.0832 | 1.00× |
| LightRAG · NanoVectorDB | 80.84% | 0.0945 | 0.1611 | 1.88× |
| EdgeQuake · in-memory storage | 80.84% | 0.1577 | 0.2657 | 3.13× |
| Microsoft GraphRAG · LanceDB | 80.84% | 2.2131 | 3.1177 | 43.91× |

The ratios compare lookup time on small candidate pools. Storage, persistence and API overhead differ. The timings exclude shared embedding generation, index construction, graph extraction and LLM answer generation.

### Lexical, hybrid and persistent retrieval

Recall@5 measures the average fraction of supporting records found in the first five results. MRR@5 rewards placing the first relevant result near the top. Higher scores are better for both.

| Retrieval component | Recall@5 | MRR@5 | Median (ms) | P95 (ms) |
|---|---:|---:|---:|---:|
| LLM-KG · lexical + rerank | 77.54% | 0.8083 | 0.0884 | 0.1725 |
| LLM-KG · vector + lexical + rerank | 80.35% | 0.8147 | 0.1526 | 0.2677 |
| LLM-KG · SQLite basic query | 79.10% | 0.8279 | 1.1607 | 1.6022 |
| Graphiti · Relate + rank fusion | 77.51% | 0.7785 | 81.7851 | 161.0606 |
| Hindsight · pgvector + text + rank fusion | 76.01% | 0.7469 | 7.4691 | 18.5383 |
| MemoryGraph · local recall | 57.26% | 0.5812 | 155.9041 | 431.0309 |

LLM-KG's SQLite query had the highest MRR@5 in this run, while vector lookup recovered a larger share of the supporting records. The SQLite path used a mock answer provider. Hindsight included database round trips, and MemoryGraph performed its own encoding and filtering. These differences limit direct latency comparisons across products.

### CLI performance on a local workspace

The CLI's `search --mode hybrid` combines local results with graph communities. The in-memory hybrid benchmark above combines vector and lexical matches. On a workspace with **2,714 documents and 25,122 claims**, caching communities reduced repeated CLI search time as follows.

| Search mode | Before caching (ms) | Warm cache (ms) | Speedup |
|---|---:|---:|---:|
| Global | 383.86 | 11.39 | 33.7× |
| Hybrid | 401.79 | 19.12 | 21.0× |

The first global search took **756.54 ms** to build and read the community index. Changes to the underlying records or a claim validity boundary trigger a rebuild. Each median includes process startup and seven runs of one repeated query after warmup. In a separate 300-pair test, authenticated loopback RPC latency stayed effectively unchanged at 0.987 ms before and 0.986 ms after the release.

An earlier [Python 0.2 versus Rust CLI comparison](docs/performance.md#results) measured a 5.40× speedup for local queries on a synthetic graph. Median latency fell from 462.44 to 85.59 ms and peak resident memory fell from 145.56 to 39.09 MiB.

[Per-dataset results](benchmarks/results.md) · [Versions, methods and reproduction steps](benchmarks/README.md) · [Numeric snapshot](benchmarks/run.json.gz)

Recompute the public retrieval tables from the archived rankings and timings with Python 3.11 or newer.

```sh
python3 benchmarks/report.py --snapshot benchmarks/run.json.gz | diff - benchmarks/results.md
```

## Install

The project uses Rust 1.98.0, selected by `rust-toolchain.toml`. Install Rust with rustup and a native linker. On Linux, install the OpenSSL development headers and pkg-config for PostgreSQL TLS. Cargo installs both `llm-kg` and `llm-kg-rpc`.

```bash
cargo install --path . --locked
```

For a local build, use `cargo build --release --locked` and run either executable from `target/release/`. The binaries include the default prompts, extraction schema and migrations. Files in the workspace's `config/prompts/` take precedence.

### Upgrading from 0.2

Replace calls to `python -m llm_kg` with `llm-kg`. Update any Python API callers to use the Rust library, CLI JSON output, or the NOX context RPC. The Rust release does not install a Python module. Existing TOML files, JSONL records, Markdown pages and operation receipts can stay in place. Run `llm-kg db migrate` before using an existing PostgreSQL workspace. Migration 006 adds decision and import provenance to reasoning traces. Migration 007 adds trigram indexes on claim and evidence text. The supplied vector column expects 1536 dimensions.

### Checks

See [local CLI performance](docs/performance.md) for measurements against Python 0.2 and instructions for reproducing the comparison.

```bash
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

To include loopback HTTP, simulated model responses, OCR and database integration, point `LLM_KG_TEST_DATABASE_URL` at a dedicated disposable PostgreSQL database with pgvector and run `cargo test --locked -- --include-ignored`. The integration suite applies migrations and writes test data. No live provider keys are required.

## Indexed retrieval

Run `llm-kg index` once after copying an existing workspace. The first search can also build its required indexes on demand. The index contains document text and should have the same access controls as the workspace. Allow extra disk space for SQLite and its write-ahead log during the initial build.

- The CLI uses a local inverted index. Graph upserts update affected rows in an existing index. Changes to JSONL files outside the application cause the affected collection to be rebuilt at the next search. Wiki searches check Markdown paths and file metadata. Avoid concurrent external file edits.
- RPC loads a read-only snapshot on first lookup. A changed generation reloads affected collections under a shared workspace lock. Claim changes rebuild the in-memory claim postings. Readers check approval, conflicts, validity, document hash and exact quote for every fresh command. Reusing an idempotency key replays the original receipt.
- Both search paths recognize short identifiers and Han text. Queries without searchable terms return no candidates. Local `basic` uses BM25. Simple `local` questions preserve the earlier lexical ranking. Relationship questions such as `Alpha indirect chain` or `Project A dependencies` use BM25 and bounded graph traversal with reciprocal rank fusion. The keyword heuristic chooses up to three hops. Only recorded connections are traversed. Explicit claim/evidence scopes bypass expansion.
- CLAW imports can contribute typed edges when accepted claims contain subject, supported predicate, object and matching evidence. Re-ingest a structured source to materialize its new graph edges. Plain text claims remain searchable without triples.
- `llm-kg corroborate CLAIM_ID` groups active, exact-quote evidence by normalized triple or identical normalized claim text. It reports distinct paths and content hashes, plus other objects for the same subject and predicate. These are review signals. The command leaves approval and conflict state unchanged.

## PostgreSQL + pgvector

Start the local pgvector database:

```bash
docker compose up -d postgres
```

Set the database URL:

```bash
export LLM_KG_DATABASE_URL="postgresql://llm_kg:llm_kg@localhost:54329/llm_kg"
```

Apply migrations:

```bash
llm-kg db init
llm-kg db status
```

Compose pins pgvector 1.0.0 on PostgreSQL 16. Existing clusters retain their installed extension until a database administrator upgrades it. Check `llm-kg db status` for the installed version. Run `llm-kg db migrate` before serving the new version. Plan time for trigram index creation on large tables.

With a database URL, ingest writes PostgreSQL records and local files. Normal questions combine separate full-text, literal and vector candidates using reciprocal rank fusion. The local graph mode adds a traversal result list. Explicit scopes and decision context continue to use local records. HNSW plan selection depends on table size and planner statistics.

The embedding provider now processes structured imports as well. `llm-kg db backfill` populates missing or changed claim and evidence vectors in resumable batches of 64. Confirm the configured provider and model before running it. An external provider receives the input text and may charge per token. Local-only workspaces require neither PostgreSQL nor an embedding service.

## CLI

```bash
llm-kg ingest raw_sources/markdown/example.md
llm-kg index
llm-kg corroborate claim_123
llm-kg export-history /path/to/new-backup-directory
llm-kg query "What policies affect Housing Project Alpha?" --mode local
llm-kg query "What evidence mentions SB 330?" --mode basic
llm-kg verify claim claim_123
llm-kg verify relation rel_123
llm-kg trace claim claim_123
llm-kg trace query trace_123
llm-kg traces list
llm-kg traces export trace_123
llm-kg context "What is the filing status?" --top-k 5
llm-kg propose relation rel_123 --change change.json
llm-kg export-proposal prop_123
llm-kg apply-plan approved-plan.json
llm-kg lint
llm-kg stats
llm-kg cross-validate --providers gemini,xai --limit 20 --output cross_validation.json
```

Use `--json` for structured output:

```bash
llm-kg --json query "What evidence mentions SB 330?"
```

Try an offline import in a fresh workspace using the included CLAW fixture.

```bash
workspace=$(mktemp -d)
LLM_KG_DATABASE_URL="" LLM_KG_PROVIDER=mock llm-kg --workspace "$workspace" ingest tests/fixtures/claw.json
llm-kg --workspace "$workspace" --json context "appeal"
```

The context provider requires active, accepted claims and evidence bound to a matching document hash and exact quote offsets. Offsets count Unicode characters. When both offsets are missing, ingest binds a unique verbatim occurrence automatically. Ambiguous, partial or mismatched references stay out of decision facts. Long documents are extracted in source windows of up to 15,000 Unicode characters, with overlap at forced boundaries. Each window can incur a wiki and extraction request. Duplicate records are merged before governance checks.

CLAW `llm-kg-import` payloads return `ingest_status: ingested` only when both claims and evidence are present. Empty structured imports return `ingest_status: empty_import`, allowing decision runtimes to keep the case blocked instead of treating an empty write as verified knowledge.

### NOX Runtime Protocol

Ingest, query, verify, trace and reasoning-trace export can emit NOX RuntimeEvent v1 NDJSON by passing global `--event-stream --runtime-context runtime-command.json` options. SQLite operation receipts and legacy files under `.llm_kg/operations/` prevent duplicate ingest and trace creation on retry.

Reasoning traces may carry decision/run/step IDs, import request ID, input claim/evidence IDs and evidence snapshot hash. NOX uses these fields to reject traces unrelated to the current decision import.

## Environment

- `LLM_KG_WORKSPACE`: workspace path; defaults to current directory.
- `LLM_KG_CONFIG`: optional path to a TOML config file; defaults to `llm_kg.toml` in the workspace.
- `LLM_KG_PROVIDER`: `mock` or `openai`; overrides config and defaults to `openai` only when `OPENAI_API_KEY` is present.
- `LLM_KG_OPENAI_MODEL`: OpenAI model; defaults to `gpt-4.1-mini`.
- `LLM_KG_OPENAI_FALLBACK_TO_MOCK`: set `true` to allow mock extraction fallback after OpenAI structured extraction errors.
- `LLM_KG_DATABASE_URL`: PostgreSQL connection string.
- `LLM_KG_EMBEDDING_PROVIDER`: `mock` or `openai`.
- `LLM_KG_EMBEDDING_MODEL`: embedding model; defaults to `text-embedding-3-small`.
- `LLM_KG_EMBEDDING_DIMENSIONS`: embedding size; defaults to `1536`.
- `LLM_KG_TOP_K`: default query hit count.
- `LLM_KG_QUERY_MODE`: `basic` or `local`; defaults to `local`.
- `LLM_KG_ONTOLOGY_PROFILE`: ontology profile; currently `generic`.
- `LLM_KG_ENFORCE_EVIDENCE`: require claims to have traceable evidence.
- `LLM_KG_ENFORCE_RELATION_TRACE`: require relations to have entity refs plus claim/evidence trace.
- `LLM_KG_PDF_PAGE_TIMEOUT_SECONDS` controls the native extraction deadline for each page and defaults to 2 seconds.
- `LLM_KG_OCR_PROVIDER`: `none` or `openai`; defaults to `none`.
- `LLM_KG_OCR_MODEL`: OpenAI Vision OCR model; defaults to the configured OpenAI model.
- `LLM_KG_OCR_MAX_PAGES`: maximum PDF pages to send to OCR; defaults to `25`.
- `LLM_KG_OCR_LAYOUT=1` opts native-text pages into the configured OCR provider too. This sends rendered page images and can replace native text with OCR output.
- `LLM_KG_OCR_TIMEOUT_SECONDS`: per-page OCR call timeout; defaults to `30`.
- `GOOGLE_GEMINI_API_KEY` or `GEMINI_API_KEY`: enables Gemini claim validation.
- `XAI_API_KEY`: enables xAI claim validation.
- `LLM_KG_VALIDATION_PROVIDERS`: comma-separated validators; defaults to `gemini,xai`.
- `LLM_KG_GEMINI_MODEL`: Gemini validator model; defaults to `gemini-2.5-flash`.
- `LLM_KG_XAI_MODEL`: xAI validator model; defaults to `grok-4.3`.

## PDF OCR And Extraction Quality

The CLI uses pdf-extract in an isolated Rust process for each page and stops the process on timeout. The Rust library uses an in-process worker with a receive timeout. When OCR is enabled, blank pages and pages that fail or time out are rendered with Hayro and sent to OpenAI Vision OCR. The resulting source text keeps explicit page markers such as:

```text
[Page 12 | ocr_text | provider=openai]
...
```

Local search indexes PDF pages, tabular text, DOCX table cells and OCR regions as `text_unit` hits. The title includes the page and any available cell coordinates or bounding box. The OCR JSON response may supply a top-left-origin bounding box on a 0–1000 grid. Only in-bounds regions whose text occurs in the transcription are stored. Coordinates come from the provider and require visual confirmation. Plain text OCR responses are also supported. This pipeline retrieves transcriptions and metadata, with no image embedding dependency.

Evidence records preserve `page_number` and `source_mode`, and source wiki pages include an extraction coverage summary. `llm-kg stats` reports extraction quality metrics such as PDF page coverage, OCR evidence count, claims with evidence, claims with page numbers, noisy entity ratio, and relation validity. `llm-kg lint` warns when PDF evidence lacks page numbers or page coverage is low.

## Multi-LLM Cross-Validation

`cross-validate` uses external LLM judges to review existing LLM-KG claim/evidence pairs. It does not re-read the whole source document. Instead, it sends each extracted claim, its evidence quote, page number, and source mode to validator providers and asks:

- Is the claim directly supported by the quote?
- Is support `full`, `partial`, `unsupported`, or `unclear`?
- Is the citation usable?
- Is the claim a useful planning fact rather than noisy document text?

Run:

```bash
llm-kg cross-validate --providers gemini,xai --limit 20 --output cross_validation.json
```

The run is stored in `graph_store/cross_validation_runs.jsonl`. If `--output` is set, the same structured result is also written to that JSON file. Consensus verdicts are:

- `accepted`: at least two independent validators support the claim and citation, with no dissenting review.
- `needs_review`: validators disagree or flag citation/planning usefulness issues.
- `rejected`: validators do not support the claim.
- `error`: no validator completed successfully for the claim.

## Config File

The project config file is TOML. Copy `llm_kg.toml.example` to `llm_kg.toml` when you want checked-in defaults for local runs:

```toml
[llm]
# "mock" runs fully offline. Use "openai" with OPENAI_API_KEY for model-backed runs.
provider = "mock"
openai_model = "gpt-4.1-mini"
fallback_to_mock = false

[database]
# Docker Compose default:
# postgresql://llm_kg:llm_kg@localhost:54329/llm_kg
url = ""

[embedding]
provider = "mock"
model = "text-embedding-3-small"
dimensions = 1536

[query]
top_k = 5
default_mode = "local"

[ontology]
profile = "generic"

[governance]
enforce_evidence = true
enforce_relation_trace = true

[ocr]
provider = "none"
model = ""
max_pages = 25
timeout_seconds = 30

[validation]
providers = "gemini,xai"
gemini_model = "gemini-2.5-flash"
xai_model = "grok-4.3"

```

Resolution order:

1. Explicit CLI or API workspace argument.
2. `LLM_KG_WORKSPACE`.
3. Current directory.
4. `<workspace>/llm_kg.toml`, unless `LLM_KG_CONFIG` points elsewhere.
5. Environment variables override matching TOML values.

Do not put secrets in `llm_kg.toml`. Keep provider API keys in the environment.

## Storage

- Raw sources are not modified.
- Wiki pages are written to `wiki/`.
- Graph JSONL files under `graph_store/` include documents, nodes, edges, claims, evidence, wiki pages, cross-validation runs and proposals.
- New traces and audit events live in `graph_store/history.sqlite3`. New CLI and RPC receipts live in `.llm_kg/receipts.sqlite3`. These files are durable state. Legacy JSONL history and JSON receipts remain readable. SQLite rows take precedence for matching IDs.
- For a consistent backup, stop writers and copy the workspace including hidden files and SQLite sidecars. `llm-kg export-history NEW_DIRECTORY` exports merged traces, audit events and receipts in the earlier directory layout. It omits source documents, graph records and wiki pages. To roll back, restore these exported history files over a separate workspace copy before using the earlier binary.
- `.llm_kg/search-v2.sqlite3` is a disposable local index. With all readers and writers stopped, its files can be moved aside and regenerated with `llm-kg index`. Keep the other workspace files.
- When configured, PostgreSQL stores `documents`, `text_units`, `wiki_pages`, `claims`, `evidence`, `entities`, `relationships`, `embeddings`, `reasoning_traces`, `ontology_schemas`, `update_proposals`, and `audit_events`.

## Rust API

```rust
use llm_kg::{Settings, build_context_bundle};
use std::path::Path;

fn main() -> anyhow::Result<()> {
    let settings = Settings::from_env(None)?;
    let ingest = settings.ingest_source(Path::new("raw_sources/markdown/example.md"))?;
    if let Some(claim) = ingest.claims.first() {
        let check = settings.verify_claim(&claim.id)?;
        let trace = settings.trace_object("claim", &claim.id)?;
        println!("Valid {} with {} trace nodes", check.valid, trace.nodes.len());
    }
    let result = settings.query_knowledge("What affects the project?", 5, "local", true)?;
    if let Some(id) = result.trace_id {
        let exported = settings.export_reasoning_trace(&id)?;
        println!("{exported}");
    }
    let bundle = build_context_bundle("appeal", &settings.workspace, 5)?;
    println!("{} governed facts", bundle.facts.len());
    Ok(())
}
```

`Settings` also exposes `verify_object`, `trace_query`, `list_reasoning_traces`, `create_proposal`, `export_proposal`, `import_kee_decision`, `apply_update_plan`, `apply_kee_plan`, `cross_validate_claims`, `lint_workspace` and `stats`. Custom providers can implement `LanguageModel` or `ClaimValidator` for `ingest_with` and `validate_with`. Database and provider calls are synchronous. Use a blocking worker when calling them from an async runtime.

## Persistent NOX Runtime v3.5 RPC

```bash
NOX_ENGINE_RPC_TOKEN='<random-secret-at-least-32-characters>' \
  llm-kg-rpc --host 127.0.0.1 --port 7402 --workspace /srv/nox/engines/kg
```

This authenticated loopback service is the canonical NOX transport. It accepts
only `context_provider/context`, returns governed source-linked facts, has no
action authority, and keeps durable idempotency receipts. The older CLI event
protocol remains available only as a migration fallback.
