# Local CLI performance

The Rust release completed a local query in 86 ms versus 462 ms for the Python 0.2 baseline on this synthetic graph. Peak resident memory for that workload fell from 146 MiB to 39 MiB. The figures below measure the complete CLI process, including startup and file I/O.

## Results

| CLI | Python ms | Rust ms | Speedup | Python MiB | Rust MiB | RSS saved |
|---|---:|---:|---:|---:|---:|---:|
| Markdown ingest | 198.72 | 102.16 | 1.95× | 39.11 | 11.22 | 71.3% |
| CLAW ingest | 355.19 | 122.91 | 2.89× | 97.11 | 61.48 | 36.7% |
| context | 332.86 | 56.47 | 5.89× | 110.12 | 33.05 | 70.0% |
| query | 462.44 | 85.59 | 5.40× | 145.56 | 39.09 | 73.1% |
| lint | 730.78 | 51.43 | 14.21× | 110.19 | 33.53 | 69.6% |
| stats (1k) | 266.46 | 13.83 | 19.27× | 46.17 | 11.94 | 74.1% |

Each cell reports the median of seven measured runs per implementation after one warm-up. The runner alternates execution order. Speedup divides median Python time by median Rust time. RSS saved is the percentage reduction in median peak resident set size.

- Host: Apple M1 Pro, arm64, macOS 27.2.1.
- Baseline: [d2701fb](https://github.com/jamessfbay/LLM-KG/commit/d2701fb616c254fa34d28de9255f783231bb44b7), CPython 3.14.3, Pydantic 2.13.4.
- Candidate: Rust 1.98.0, Cargo release profile, locked dependencies.
- Both use local JSONL and Markdown with mock providers. The runner clears inherited environment variables. It times each subprocess with a monotonic clock, including the system time utility, and reads peak RSS from that utility.

## Workloads and interpretation

Markdown ingest processes two sentences in a new workspace. CLAW ingest writes 1,000 synthetic documents with 10,000 claims and 10,000 exact quotes into a new workspace each time. Both readers use the same Python-generated graph for `context`, `query --mode local` and `lint`. The question is `Project 0042 permit`. Each query returns five hits and persists its trace. Context returns five facts. The separate `stats` case uses 100 documents with 1,000 claims and 1,000 quotes. Each CLAW import also creates a summary document.

The runner checks ingest summaries and parsed JSON results on every pair, ignoring the context capture time and sorting cited evidence by ID. The graph is synthetic and no private workspace files are needed.

The largest differences reflect algorithm changes. Rust looks up a document by ID when linting evidence and builds the evidence index once per statistics run. Python repeatedly scans documents or rebuilds the index. Small workloads also reflect interpreter and import costs. Database queries, remote APIs, OCR and persistent RPC requests have different costs and need separate measurements.

## Reproduce

Use a macOS or Linux checkout with the baseline commit available, Python 3.11 or newer, rustup, and BSD or GNU `/usr/bin/time`. The temporary Python environment is only for running the old version.

```bash
baseline=$(mktemp -d)
git archive d2701fb616c254fa34d28de9255f783231bb44b7 | tar -x -C "$baseline"
python3 -m venv "$baseline/venv"
"$baseline/venv/bin/python" -m pip install "$baseline" 'pydantic==2.13.4'
cargo build --release --locked --bins --example compare
target/release/examples/compare \
  --python "$baseline/venv/bin/python" \
  --baseline "$baseline/src" --runs 7
```

The [benchmark runner](../examples/compare.rs) creates and cleans its own temporary data. The extracted baseline and virtual environment remain in `$baseline` for repeat measurements.
