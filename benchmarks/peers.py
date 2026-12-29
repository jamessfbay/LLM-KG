"""Use upstream retrieval components only. Run from an isolated data directory."""

import asyncio
import json
import os
import sys
import tempfile
import time
import uuid
from datetime import UTC, datetime
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path("memorygraph/src").resolve()))


async def setup(engine, data, root):
    docs, vs = data["texts"], data["vectors"]
    dim = len(vs[0])

    async def finish():
        pass

    if engine == "light":
        from lightrag.kg.nano_vector_db_impl import NanoVectorDBStorage
        from lightrag.kg.shared_storage import initialize_share_data
        from lightrag.utils import EmbeddingFunc

        initialize_share_data()
        values = dict(zip(docs, vs))

        async def embed(texts, **kwargs):
            return np.array([values[t] for t in texts], np.float32)

        db = NanoVectorDBStorage(
            "chunks",
            "",
            {
                "working_dir": root,
                "embedding_batch_num": 32,
                "vector_db_storage_cls_kwargs": {"cosine_better_than_threshold": -1},
            },
            EmbeddingFunc(dim, embed),
            meta_fields={"content"},
        )
        await db.initialize()
        await db.upsert({str(i): {"content": t} for i, t in enumerate(docs)})
        await db.index_done_callback()

        async def search(q, v):
            return [
                r["id"]
                for r in await db.query(
                    q, 5, query_embedding=np.array(v, dtype=np.float32)
                )
            ]
    elif engine == "ms":
        from graphrag_vectors.lancedb import LanceDBVectorStore, VectorStoreDocument

        db = LanceDBVectorStore(db_uri=root, vector_size=dim)
        db.connect()
        db.create_index()
        db.load_documents(
            [VectorStoreDocument(id=str(i), vector=v) for i, v in enumerate(vs)]
        )

        async def search(q, v):
            return [r.document.id for r in db.similarity_search_by_vector(v, k=5)]
    elif engine == "memory":
        from memorygraph import MemoryGraph, MemoryGraphConfig

        db = MemoryGraph(MemoryGraphConfig.local(Path(root) / "m.db"))
        bank = db.create_bank("bench")
        for i, doc in enumerate(docs):
            obs = db.observe(doc, bank="bench", source_key=str(i))
            db.assert_claim(
                bank="bench",
                subject="record " + str(i),
                predicate="contains",
                object=doc,
                object_kind="string",
                observation_id=obs.id,
                excerpt=doc,
            )

        async def search(q, v):
            return [
                h.event_id
                for h in db.recall(
                    bank_id=bank.id, query_text=q, max_items=5, max_tokens=100000
                )
            ]

        async def finish():
            db.close()
    elif engine == "graphiti":
        from graphiti_core.driver.relate_driver import RelateDriver
        from graphiti_core.edges import EntityEdge
        from graphiti_core.nodes import EntityNode
        from graphiti_core.search.search_filters import SearchFilters
        from graphiti_core.search.search_utils import rrf

        db = await RelateDriver.open()
        await db.graph_ops.build_indices_and_constraints(db)
        nodes = [
            EntityNode(name="document " + str(i), group_id="bench")
            for i in range(len(docs) + 1)
        ]
        for node in nodes:
            await db.entity_node_ops.save(db, node)
        keys = {}
        for i, (doc, v) in enumerate(zip(docs, vs)):
            edge = EntityEdge(
                group_id="bench",
                name="HAS_TEXT",
                source_node_uuid=nodes[0].uuid,
                target_node_uuid=nodes[i + 1].uuid,
                fact=doc,
                fact_embedding=v,
                created_at=datetime.now(UTC),
            )
            await db.entity_edge_ops.save(db, edge)
            keys[edge.uuid] = str(i)

        async def search(q, v):
            dense = await db.search_ops.edge_similarity_search(
                db, v, SearchFilters(), ["bench"], limit=20, min_score=-1
            )
            lexical = await db.search_ops.edge_fulltext_search(
                db, q, SearchFilters(), ["bench"], limit=20
            )
            return [
                keys[k]
                for k in rrf([[e.uuid for e in items] for items in [dense, lexical]])[
                    0
                ][:5]
            ]

        async def finish():
            await db.close()
    elif engine == "hs":
        import asyncpg
        from hindsight_api.engine.memories.pg.recall import (
            retrieve_semantic_bm25_combined_sql,
        )
        from hindsight_api.engine.search.fusion import reciprocal_rank_fusion

        db = await asyncpg.connect(os.environ["ARENA_PG"])
        schema = "bench_" + uuid.uuid4().hex
        from hindsight_api.schema_context import _current_schema

        _current_schema.set(schema)
        await db.execute("CREATE EXTENSION IF NOT EXISTS vector")
        await db.execute("CREATE SCHEMA " + schema)
        await db.execute("SET search_path TO " + schema + ",public")
        await db.execute(
            f"""CREATE TABLE memory_units (id uuid primary key,bank_id text,text text,context text,event_date timestamptz,occurred_start timestamptz,occurred_end timestamptz,mentioned_at timestamptz,fact_type text,document_id text,chunk_id text,tags text[] default '{{}}',metadata jsonb default '{{}}',proof_count integer default 1,embedding vector({dim}),search_vector tsvector generated always as (to_tsvector('english',text)) stored)"""
        )
        await db.executemany(
            "INSERT INTO memory_units(id,bank_id,text,context,fact_type,document_id,embedding) VALUES($1,'bench',$2,'','world',$3,$4::text::vector)",
            [
                (uuid.uuid4(), doc, str(i), json.dumps(v))
                for i, (doc, v) in enumerate(zip(docs, vs))
            ],
        )
        await db.execute(
            "CREATE INDEX ON memory_units USING gin(search_vector);ANALYZE memory_units"
        )

        async def search(q, v):
            r = (
                await retrieve_semantic_bm25_combined_sql(
                    db,
                    json.dumps(v),
                    q,
                    "bench",
                    ["world"],
                    20,
                    min_semantic=-1,
                    min_keyword=0,
                )
            )["world"]
            return [
                x.retrieval.document_id
                for x in reciprocal_rank_fusion([r.semantic, r.bm25])[:5]
            ]

        async def finish():
            await db.execute("DROP SCHEMA " + schema + " CASCADE")
            await db.close()
    else:
        raise ValueError(engine)
    return search, finish


async def run(engine, name, root):
    data = json.loads(Path(name + ".input").read_text())
    search, finish = await setup(engine, data, root)
    pairs = list(zip(data["queries"], data["qv"]))
    samples = []
    answers = []
    for q, v in pairs[:5]:
        await search(q, v)
    for i in range(int(os.getenv("ROUNDS", "3"))):
        for q, v in pairs:
            start = time.perf_counter_ns()
            answer = await search(q, v)
            samples.append((time.perf_counter_ns() - start) / 1e6)
            if i == 0:
                answers.append(answer)
    await finish()
    assert any(answers), "no results"
    Path(name + "." + engine + ".out").write_text(
        json.dumps({"ms": samples, "ids": answers})
    )
    print(engine, name, "ok", len(samples), flush=True)


if __name__ == "__main__":
    for name in sys.argv[2:] or ["long", "topo", "medical"]:
        with tempfile.TemporaryDirectory() as d:
            asyncio.run(run(sys.argv[1], name, d))
