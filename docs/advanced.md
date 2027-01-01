# Evidence history, search and agent tools

The examples use a local workspace. Add `--workspace PATH` before the command to select another one. Back up the whole workspace while writers are stopped, including the SQLite databases and any WAL files. Historical records can retain content after a source is edited or deleted.

## Fact validity and observation time

```sh
llm-kg timeline-init
llm-kg --json context "appeal" --valid-at 2026-06-01T00:00:00Z
llm-kg --json context "appeal" --valid-at 2026-06-01T00:00:00Z --known-at 2026-12-28T12:00:00Z
llm-kg conflicts --valid-at 2026-06-01T00:00:00Z
```

Use an actual recorded checkpoint or a later time for `--known-at`. The two clocks are independent. Validity defaults to now and uses [start, end). Without knowledge time, context uses current records. History begins at the first checkpoint or tracked write, including an initial snapshot of any existing local records. Queries before that point or beyond now fail. Later corrections cannot recreate earlier, unrecorded history.

Local writes track versions of claims, documents and evidence together for each ingest in `graph_store/timeline.sqlite3`. After manual JSONL edits, run `timeline-init` to capture the new state. The next tracked write also detects external changes. When recovering from an interrupted write, verify JSONL integrity before creating a new checkpoint. The history database and the files have separate commits. History reads reconstruct the selected snapshot in memory.

Fresh CLI, MCP and NOX context requests withhold competing active values with the same normalized subject and predicate. Matching folds case and whitespace. The single-value list is `status`, `has_status`, `state`, `capacity`, `unit_count`, `height`, `deadline`, `address`, and [six Chinese predicates](../src/timeline.rs) for status, capacity, unit count, height, deadline and address. See `slot` for the exact spellings. There is no semantic aliasing or unit conversion. The `conflicts` command lists these automatic candidates. Existing explicit conflicts still block facts independently. Resolve conflicts through review. Replayed NOX receipts preserve the original result.

## Search and visualize

```sh
llm-kg search "overview" --mode global
llm-kg search "Which projects depend on flood studies?" --mode hybrid --top-k 8
llm-kg communities
llm-kg graph --output atlas.html
```

`search` is exploratory and uses the local workspace. Use `context` for decision-grade evidence. The existing `query` API retains its basic/local modes, optional PostgreSQL path and traces. `search` accepts 1–100 results. Its default auto mode routes overview expressions to global, multi-hop cues to hybrid, and other queries to basic. Local uses the existing graph expansion heuristics. Global builds a graph from accepted, conflict-free, currently valid claims with bound citations, falling back to document-to-claim links when triples are absent. Deterministic label propagation runs for up to 20 passes. Communities include short extractive summaries and source IDs. Global ranks communities and interleaves relevant links. Hybrid fuses local and global ranks. The first global lookup builds a disposable community and word-position index in `.llm_kg/communities-v1.sqlite3`. Changes to claims, documents or evidence, clock rollback and validity boundaries cause a rebuild. The `communities` and `graph` commands read the full graph.

All search modes rerank by coverage and adjacent query terms by default. To opt into a remote reranker set `LLM_KG_RERANK_URL` to a trusted endpoint and `LLM_KG_RERANK_MODEL` to its model ID. `LLM_KG_RERANK_KEY` supplies an optional bearer token. This sends the query and candidate text to the endpoint. The POST body has `model`, `query`, `documents` and `top_n`. Return `results` with a unique zero-based `index` and numeric `relevance_score` for every candidate. Invalid responses fail the search.

The offline HTML embeds all qualifying claim text and citations. Keep the file private. Choose a community, filter the list or select a node. The drawing displays up to 20 matching links, with the complete selection in the side panel. An existing file is never overwritten.

![Interactive evidence atlas using fictional project data](atlas.png)

## Agent memory and images

```sh
llm-kg remember planner "Upload timed out" --outcome failure
llm-kg remember planner "Upload succeeded in batches" --outcome success
llm-kg recall planner upload
llm-kg reflect planner
llm-kg forget planner MEMORY_ID
llm-kg image-add first.png
llm-kg image-search second.jpg --top-k 5
```

The agent name scopes observations in `graph_store/agents.sqlite3`. A write or deletion recomputes recurring terms, outcomes, an example and source IDs. These are advisory frequency-based patterns. They never approve facts. Deletion removes live rows and derived references, with no guarantee of erasure from backups. Agent names are namespaces within a trusted workspace.

Image indexing is explicit. PNG and JPEG files are limited to 32 MiB, 8192 pixels per axis and decoder allocation limits. The local 216-dimensional descriptor combines an 8×8 RGB grid and channel histograms. Cosine retrieval measures visual similarity in color and layout. It offers no text-to-image or semantic model. The SHA-256 content ID, path and vector live in `graph_store/images.sqlite3`.

## MCP and tenant access

```sh
llm-kg --workspace /srv/knowledge mcp --agent planner
llm-kg --workspace /srv/knowledge mcp --agent planner --write
```

Use an MCP stdio client with newline-delimited JSON-RPC and a maximum frame of 1 MiB. The server supports [MCP tools](https://modelcontextprotocol.io/specification/2025-11-25/server/tools) with protocol version 2025-11-25. Read tools are `context`, `conflicts`, `recall` and `reflect`. The second invocation additionally exposes `remember` and `forget`. Only the operator selects the workspace and agent. HTTP remains loopback-only NOX 3.5 with health and context operations.

For multi-tenant service set `LLM_KG_TENANTS` to an operator-owned JSON policy path, for example

```json
[
  {"tenant":"blue","role":"health","token_env":"BLUE_PROBE"},
  {"tenant":"blue","role":"reader","token_env":"BLUE_READ"},
  {"tenant":"red","role":"writer","token_env":"RED_WRITE"}
]
```

Supply unique random printable ASCII secrets of at least 32 characters in the named process variables. The policy replaces the single NOX token. HTTP selects the workspace from the bearer token. For MCP set `LLM_KG_MCP_TOKEN` in the trusted launcher. Health credentials can only check HTTP health. Readers can query their tenant. Writers may also use MCP memory mutations when launched with `--write`. NOX provides no write operation.

Tenant data lives in `WORKSPACE/tenants/<slug>`. Provision data with trusted local CLI commands targeting that directory. Lowercase ASCII letters, digits, hyphens and underscores are allowed. Keep the workspace and policy under operator control, disallow user-supplied filesystem links and deny tenants shell access to the service account. The boundary applies to RPC and MCP tool calls. A local user with filesystem or process access can read the underlying data and credentials.
