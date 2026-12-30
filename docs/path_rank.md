# Git path ranking (development only)

From LLM-KG, build only this example and run the Python stdlib checks:

```sh
cargo build --offline --locked --release --example path_rank
python3 tests/test_path_rank.py -v
```

Run `target/release/examples/path_rank` without arguments. Send one UTF-8
JSON object per stdin line, including the complete repository-relative Git
paths from the pinned tree. Example input and corresponding flushed stdout:

```json
{"question":"Fix scaleFrame","files":["src/scale-frame.ts","src/other.rs"],"limit":5}
```

```json
{"lexical":["src/scale-frame.ts","src/other.rs"],"structure":["src/scale-frame.ts","src/other.rs"],"hybrid":["src/scale-frame.ts","src/other.rs"]}
```

All fields are required: a nonblank question, an array of nonempty path
strings without NUL, and a nonnegative integer limit. Invalid records,
including unknown fields such as labels, stop the stream with a line number
on stderr and nonzero exit. Paths are opaque data: never opened or executed.
Exact duplicates collapse to their first occurrence. Each arm returns
`min(limit, unique path count)` original paths, breaking ties by input order.
An empty array or zero limit yields three empty arrays.

- **Lexical:** KG PassageIndex BM25 weighting on Unicode path terms, split
  at punctuation and CamelCase boundaries. Only query matches are retained.
- **Structure:** favors matching identifiers and filename stems over
  directory terms and extensions.
- **Hybrid:** sums max-normalized lexical and structure scores, prioritizing
  longer matching path suffixes, full paths and case-sensitive references,
  including filenames followed by line numbers.

The caller supplies the Git inventory and owns the explicit and frequency
baselines, labels and repair evaluation. The tests include 100,000 paths.
