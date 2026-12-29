# Retrieval comparison · 2026-12-28

[Results for every dataset and adapter](results.md) · [Numeric snapshot](run.json.gz) · [Rust runner](../examples/arena.rs) · [Peer adapters](peers.py)

## What the measurements support

On an Apple M1 Pro, the four vector-only adapters returned the same ordered top five for all 240 questions. With precomputed vectors, LLM-KG's exact cosine loop took 0.0504 ms at the median, LightRAG's NanoVectorDB path 0.0945 ms, EdgeQuake's in-memory path 0.1577 ms and Microsoft GraphRAG's LanceDB path 2.2131 ms. This compares small-corpus search and API overhead. Storage, language bindings, payloads and persistence differ. There is no basis here for an end-to-end speedup claim.

The LLM-KG SQLite basic query achieved the highest pooled MRR@5 in this run (0.8279). Its recall was 79.10%. The vector-only rows had higher recall (80.84%). Adding lexical fusion and local reranking to the Rust vector path gave 80.35% recall and 0.8147 MRR. On the cross-page slice the vector-only rows recovered every required page for 63 of 80 questions. The corresponding SQLite count was 58. Differences of a few questions are weak evidence for changing defaults.

All adapters ran on macOS 27.2.1, arm64, Rust 1.98.0 release builds or CPython 3.13.2. One client issued sequential requests per adapter. We ran the peer adapters serially and timed the Rust variants separately. Other host activity was uncontrolled. Five queries warmed each adapter per dataset, then three passes of 80 questions measured 720 calls per row, 7,200 total. Quality uses the first measured pass only. P50 is the sample median and P95 uses nearest rank. The pooled percentiles use all latencies, without averaging per-dataset percentiles.

- Recall@5 averages the fraction of each question's labeled supporting IDs recovered in the top five.
- All@5 is the fraction of questions with every labeled support in the top five.
- MRR@5 averages the reciprocal rank of the first labeled hit, using zero for misses.

Index construction, graph extraction, shared embedding generation, API calls to LLMs and generative answer grading are outside these timings. The comparison omits official QA leaderboards, full-corpus distractors, visual reasoning, production-scale concurrency, agent retention accuracy and time-aware rejection scoring. Time validity and conflict suppression have separate [functional tests](../tests/advanced.rs).

## Public data and preparation

The three slices take the first 80 eligible questions in source order. Selection is deterministic and potentially biased. Whitespace is normalized. The adapters receive passages, queries and vectors. Gold labels are held separately for scoring.

| Slice | Corpus | Target |
|---|---|---|
| [LongMemEval](https://huggingface.co/datasets/xiaowu0162/longmemeval-cleaned) | 208 pooled Oracle sessions, 207 dimensions | Supporting session IDs, excluding abstention questions and incomplete labels |
| [TopoGraphRAG-Bench](https://huggingface.co/datasets/diandianone123/topographrag-bench) | 359 OCR pages, 256 dimensions | Multiple distinct supporting pages, all present in the text corpus |
| [GraphRAG-Bench medical](https://huggingface.co/datasets/GraphRAG-Bench/GraphRAG-Bench) | 583 unique evidence passages from the first 300 records, 256 dimensions | Supporting passages within this restricted candidate pool |

The medical slice uses a different project from the [textbook benchmark](https://github.com/jeremycp3/GraphRAG-Bench). Pooling gold passages makes this an easier candidate-ranking task. It provides no evidence of medical answer quality. All shared vectors use corpus-fitted unigram/bigram TF-IDF with English stop words, truncated SVD, seed 7 and L2 normalization. No query labels train the encoder. MemoryGraph instead uses its built-in local recall pipeline.

## Timed boundaries

| Adapter | What ran |
|---|---|
| LLM-KG cosine | Rust `VectorIndex::nearest`, normalized float32 vectors and exact top five |
| [EdgeQuake](https://github.com/raphaelmansuy/edgequake/tree/2a2eeb11ed96b7bb9c2342bd42a0c155b9f5df15) 0.40.13 | Upstream `MemoryVectorStorage::query` through [edge.rs](edge.rs) |
| [LightRAG](https://github.com/HKUDS/LightRAG) 1.5.8 | `NanoVectorDBStorage.query` with nano-vectordb 0.0.4.3 and precomputed query embeddings |
| [Microsoft GraphRAG](https://github.com/microsoft/graphrag) 3.3.0 | `LanceDBVectorStore.similarity_search_by_vector` with LanceDB 0.38.0 on disk |
| LLM-KG lexical and hybrid | Rust `PassageIndex` over plain passages. Lexical ranking uses BM25 and a term/phrase second pass. Hybrid adds 32 cosine candidates with reciprocal rank fusion. The CLI `search --mode hybrid` instead combines local and community search and has a different cost. |
| [Graphiti](https://github.com/getzep/graphiti) 1.0.1 | Relate 1.0.1 with one fact edge per passage, edge similarity and full text (20 each), upstream RRF |
| [Hindsight](https://github.com/vectorize-io/hindsight) 1.4.1 | Slim package SQL retrieval and upstream RRF, local Docker PostgreSQL 16 with pgvector, native English GIN, dedicated minimal schema. Includes SQL round trips and vector serialization. No API service or neural reranker. |
| [MemoryGraph](https://github.com/xbrxr03/memorygraph/tree/45696fad58665859a42ed9d80a3dcc0487cf1fc7) 0.1.0b1 | Local SQLite bank with one observation and assertion per passage, `recall` including its internal encoding and filtering |
| LLM-KG SQLite | One Evidence row per passage, persistent index and `Settings::query_knowledge` in basic mode with mock provider and trace persistence disabled |

UUIDs and backend tie ordering may vary between runs. For example, preliminary Hindsight and MemoryGraph recalls were 76.94% and 57.67%, compared with 76.01% and 57.26% in the final run. Only the final run is archived. A clean rerun of preparation and all four Rust paths reproduced every ordered top-five list. The largest difference in regenerated SVD coordinates was below 4e-9.

## Recompute the tables without downloads

From the repository root, use Python 3.11 or newer. The compressed snapshot contains local integer document IDs, labels, corpus sizes and durations in milliseconds. It contains no passage text, questions or model credentials.

```sh
python3 benchmarks/report.py --snapshot benchmarks/run.json.gz | diff - benchmarks/results.md
```

## Run the comparison

Use a fresh work directory on a machine with Cargo, Python 3.13, Git, curl and tar with zstd support. The application is Rust. Python is used only for preparing this evaluation, running upstream Python libraries and scoring. Run the following blocks in the same shell.

```sh
cargo build --release --locked --example arena
mkdir -p tmp/comparison
cd tmp/comparison
hf=https://huggingface.co/datasets
topo=$hf/diandianone123/topographrag-bench/resolve/8fa57cd3aba51a6d1581ba21d7474fd3dd80fbaa
curl -fL "$hf/xiaowu0162/longmemeval-cleaned/resolve/main/longmemeval_oracle.json" -o oracle.json
curl -fL "$topo/manifest.json" -o manifest.json
curl -fL "$topo/annotations/benchmark.json" -o bench.json
curl -fL "$topo/archives/page_content.tar.zst" -o pages.tar.zst
curl -fL "$hf/GraphRAG-Bench/GraphRAG-Bench/resolve/dc3a111e77dbaf8bbaf51ef331f3cfc9b1b5c546/Datasets/Questions/medical_questions.json" -o medq.json
shasum -a 256 -c ../../benchmarks/inputs.sha256
mkdir -p pages
tar -xf pages.tar.zst -C pages
python3.13 -m venv venv
venv/bin/python -m pip install numpy==2.6.0 scikit-learn==1.10.0 lightrag-hku==1.5.8 nano-vectordb==0.0.4.3 'graphiti-core[relate]==1.0.1' graphrag==3.3.0 lancedb==0.38.0
git clone https://github.com/xbrxr03/memorygraph memorygraph
git -C memorygraph checkout 45696fad58665859a42ed9d80a3dcc0487cf1fc7
git clone https://github.com/raphaelmansuy/edgequake edge
git -C edge checkout 2a2eeb11ed96b7bb9c2342bd42a0c155b9f5df15
mkdir -p edge_adapter/src
cp ../../benchmarks/edge.toml edge_adapter/Cargo.toml
cp ../../benchmarks/edge.rs edge_adapter/src/main.rs
cargo build --release --manifest-path edge_adapter/Cargo.toml
python3.13 -m venv hs
hs/bin/python -m pip install hindsight-api-slim==1.4.1 asyncpg==0.32.0
```

Point `ARENA_PG` at a disposable local PostgreSQL 16 database with pgvector installed and permissions to create the extension and schemas. The adapter creates and drops its own randomly named schema. Hindsight may warn about missing local ML dependencies because its API defaults include neural models. The SQL and fusion functions used here do not call those models.

```sh
export VECLIB_MAXIMUM_THREADS=1
venv/bin/python ../../benchmarks/prepare.py
edge_adapter/target/release/eq-run long topo medical
for adapter in light ms graphiti memory
do
  venv/bin/python ../../benchmarks/peers.py "$adapter"
done
HINDSIGHT_API_TEXT_SEARCH_EXTENSION=native hs/bin/python ../../benchmarks/peers.py hs
../../target/release/examples/arena long topo medical
venv/bin/python ../../benchmarks/report.py --save repeat.json.gz > repeat.md
```

## Application regression check

Separate from the public comparison, two temporary copies of the same private workspace (2,714 documents and 25,122 claims) ran the release executables from baseline `6c11b6c` and this change with a mock provider. No private records are included. One repeated query limits generalization.

| Local operation | Baseline median ms | Current median ms |
|---|---:|---:|
| CLI context, 9 alternating pairs after warmup | 10.307 | 10.206 |
| CLI local query, 9 alternating pairs after warmup | 14.843 | 14.873 |
| Loopback authenticated RPC, 300 alternating pairs after warmup | 0.987 | 0.986 |

The initial 21-call sequential RPC runs measured 0.905 and 1.169 ms. The larger interleaved check used 20 warmup pairs, fresh receipt keys and verified equal outputs after timestamp normalization. Its P95 was 1.785 and 1.791 ms respectively. This is effectively unchanged. The new full index took 8.19 s and about 245 MiB. Eight clients over 100 fresh RPC calls on the new version measured 2.70 ms median and 7.69 ms P95.

### Community cache on the same workspace

A separate CLI measurement ran the new `search` command with the same query in fresh workspace copies, once before adding the community cache and once after. Each median includes process startup and seven measurements following one warmup. Five results were returned on each invocation. The first global call on the cached build spent 756.54 ms building and reading the index. Hybrid reused it. These figures measure the cost tradeoff within the new implementation. The older main branch had no global or hybrid command.

| Search mode | Before caching, median ms | With warm cache, median ms |
|---|---:|---:|
| Basic control | 14.24 | 16.27 |
| Global | 383.86 | 11.39 |
| Hybrid | 401.79 | 19.12 |

These measurements include no external reranker. A changed claim, document or evidence file, or crossing a claim validity boundary, requires another cold build. Repeated queries benefit most when the workspace changes infrequently.
