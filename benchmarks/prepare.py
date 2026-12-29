"""Offline evaluation only. No answer text or labels enter the searchable records."""

import json
import sys
from pathlib import Path

from sklearn.decomposition import TruncatedSVD
from sklearn.feature_extraction.text import TfidfVectorizer
from sklearn.preprocessing import normalize


def read(path):
    return json.loads(Path(path).read_text())


def clean(s):
    return " ".join(s.split())


def longmem():
    docs = {}
    for x in read("oracle.json"):
        if x["question_id"].endswith("_abs"):
            continue
        ids = x["haystack_session_ids"]
        if not x["answer_session_ids"] or not set(x["answer_session_ids"]) <= set(ids):
            continue
        for key, turns in zip(ids, x["haystack_sessions"]):
            docs[key] = clean(" ".join(t["content"] for t in turns))
        yield docs, x["question"], x["answer_session_ids"]


def topo():
    docs = {}
    files = {
        x["doc_id"]: x["files"]["page_content"]
        for x in read("manifest.json")["documents"]
    }
    for x in read("bench.json"):
        doc = x["doc_id"]
        if not any(k[0] == doc for k in docs):
            for line in (Path("pages") / files[doc]).read_text().splitlines():
                p = json.loads(line)
                if p["ocr_text"].strip():
                    docs[(doc, p["page"])] = clean(p["ocr_text"])
        gold = {(doc, r["page_id"]) for r in x.get("evidence_sources", [])}
        if len(gold) > 1 and gold <= docs.keys():
            yield docs, x["question"], sorted(gold)


def medical():
    pool = read("medq.json")[:300]
    docs = {clean(e): clean(e) for x in pool for e in x["evidence"] if clean(e)}
    for x in pool:
        labels = list(dict.fromkeys(clean(e) for e in x["evidence"] if clean(e)))
        if labels:
            yield docs, x["question"], labels


def prepare(name, loader, n):
    qs = []
    for docs, q, gold in loader():
        qs.append((q, gold))
        if len(qs) == n:
            break
    ids = {key: str(i) for i, key in enumerate(docs)}
    texts = list(docs.values())
    enc = TfidfVectorizer(
        stop_words="english", sublinear_tf=True, ngram_range=(1, 2), max_features=40000
    )
    corpus = enc.fit_transform(texts)
    svd = TruncatedSVD(n_components=min(256, len(texts) - 1), random_state=7)
    vec = normalize(svd.fit_transform(corpus)).astype("float32")
    query = normalize(svd.transform(enc.transform([q for q, _ in qs]))).astype(
        "float32"
    )
    assert len(qs) == n and len(texts) == len(vec)
    packet = {
        "texts": texts,
        "queries": [q for q, _ in qs],
        "vectors": vec.tolist(),
        "qv": query.tolist(),
    }
    Path(name + ".input").write_text(json.dumps(packet))
    Path(name + ".gold").write_text(
        json.dumps([[ids[i] for i in gold] for _, gold in qs])
    )
    print(
        name,
        len(texts),
        len(qs),
        vec.shape[1],
        sum(not x.any() for x in query),
        flush=True,
    )


for name, fn in [("long", longmem), ("topo", topo), ("medical", medical)]:
    prepare(name, fn, int(sys.argv[1]) if len(sys.argv) > 1 else 80)
