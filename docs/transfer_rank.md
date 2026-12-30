# Transfer ranking (development only)

From LLM-KG, build and test the standalone example:

```sh
cargo build --locked --release --example transfer_rank
python3 tests/test_transfer_rank.py
```

Run `target/release/examples/transfer_rank` without arguments. Send one JSON
object per stdin line. Each valid line produces one flushed stdout line:

```json
{"question":"Revenue in 2023?","passages":[{"id":"a","text":"Revenue"},{"id":"b","text":"2023 | $42"}],"prefix":["a"],"limit":2}
```

```json
{"lexical":["a","b"],"structure":["a","b"],"hybrid":["a","b"],"coverage":["a","b"]}
```

All fields are required. Question and unique passage IDs must be nonblank
strings. Text may be empty. Prefix IDs must be distinct and present.
The nonnegative integer limit includes the entire prefix and cannot be
smaller than it. Results fill up to the smaller of limit and passage count,
including zero. Unknown fields (including labels) or invalid records stop the
stream with a line-numbered stderr diagnostic and nonzero exit.

Lexical uses the crate's PassageIndex on keywords, splitting paths and
normalizing CamelCase and snake_case. Structure weights matched identifiers,
numbers and years, plus value and table cues. Hybrid adds the two scores
after dividing each by its maximum. Coverage greedily adds unseen query
terms relative to the prefix and previous picks, then favors relevant new
context and higher hybrid scores. Remaining ties use passage input order.
IDs are opaque. The caller owns the baseline, labels and evaluation.
