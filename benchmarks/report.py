"""Validate output and generate the Markdown tables. No third-party dependencies."""

import argparse
import gzip
import json
from math import ceil, isfinite
from pathlib import Path
from statistics import mean, median

engines = {
    "dense": "LLM-KG · cosine",
    "edge": "EdgeQuake · memory",
    "light": "LightRAG · NanoVectorDB",
    "ms": "Microsoft GraphRAG · LanceDB",
    "bm25": "LLM-KG · lexical + rerank",
    "hybrid": "LLM-KG · hybrid + rerank",
    "graphiti": "Graphiti · Relate + RRF",
    "hs": "Hindsight · pgvector + text + RRF",
    "memory": "MemoryGraph · recall",
    "sqlite": "LLM-KG · SQLite basic query",
}
datasets = ["long", "topo", "medical"]

parser = argparse.ArgumentParser()
source = parser.add_mutually_exclusive_group()
source.add_argument("--snapshot", type=Path, help="Recompute from a saved run")
source.add_argument(
    "--save", type=Path, help="Archive numeric ranks, labels and timings"
)
args = parser.parse_args()
raw = json.loads(gzip.decompress(args.snapshot.read_bytes())) if args.snapshot else {}


def read(name):
    if name not in raw:
        if args.snapshot:
            raise ValueError(f"Incomplete snapshot: {name}")
        raw[name] = json.loads(Path(name).read_text())
    return raw[name]


def score(dataset, engine):
    values = read(f"{dataset}.{engine}.out")
    ids, times = values["ids"], values["ms"]
    gold = read(dataset + ".gold")
    n = sizes[dataset]
    assert len(ids) == len(gold) == 80 and len(times) == 3 * len(ids)
    assert all(isfinite(t) and t > 0 for t in times)
    assert any(ids)
    rows = []
    for hits, labels in zip(ids, gold):
        assert len(hits) == len(set(hits)) <= 5 and labels
        assert all(str(int(i)) == i and 0 <= int(i) < n for i in hits + labels)
        relevant = set(labels)
        rr = next((1 / i for i, h in enumerate(hits, 1) if h in relevant), 0)
        rows.append(
            (
                len(relevant.intersection(hits)) / len(relevant),
                int(relevant.issubset(hits)),
                rr,
            )
        )
    return rows, times


if not args.snapshot:
    raw["sizes"] = {
        d: len(json.loads(Path(d + ".input").read_text())["texts"]) for d in datasets
    }
sizes = raw["sizes"]
if not __debug__:
    raise RuntimeError("Run without -O to enable validation")
for title, group in [("Pooled", datasets)] + [(d, [d]) for d in datasets]:
    print(f"## {title}\n")
    print("| Engine | Recall@5 | All@5 | MRR@5 | p50 ms | p95 ms |")
    print("|---|---:|---:|---:|---:|---:|")
    for engine, label in engines.items():
        results, ms = [], []
        for d in group:
            rows, times = score(d, engine)
            results.extend(rows)
            ms.extend(times)
        recall, complete, mrr = map(mean, zip(*results))
        p95 = sorted(ms)[ceil(0.95 * len(ms)) - 1]
        print(
            f"| {label} | {recall:.2%} | {complete:.2%} | {mrr:.4f} | {median(ms):.4f} | {p95:.4f} |"
        )
    if group[-1] != datasets[-1] or len(group) > 1:
        print()
if args.save:
    args.save.write_bytes(
        gzip.compress(json.dumps(raw, separators=(",", ":")).encode(), mtime=0)
    )
