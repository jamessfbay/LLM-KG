## Pooled

| Engine | Recall@5 | All@5 | MRR@5 | p50 ms | p95 ms |
|---|---:|---:|---:|---:|---:|
| LLM-KG · cosine | 80.84% | 70.42% | 0.8121 | 0.0504 | 0.0832 |
| EdgeQuake · memory | 80.84% | 70.42% | 0.8121 | 0.1577 | 0.2657 |
| LightRAG · NanoVectorDB | 80.84% | 70.42% | 0.8121 | 0.0945 | 0.1611 |
| Microsoft GraphRAG · LanceDB | 80.84% | 70.42% | 0.8121 | 2.2131 | 3.1177 |
| LLM-KG · lexical + rerank | 77.54% | 64.58% | 0.8083 | 0.0884 | 0.1725 |
| LLM-KG · hybrid + rerank | 80.35% | 68.33% | 0.8147 | 0.1526 | 0.2677 |
| Graphiti · Relate + RRF | 77.51% | 63.75% | 0.7785 | 81.7851 | 161.0606 |
| Hindsight · pgvector + text + RRF | 76.01% | 62.92% | 0.7469 | 7.4691 | 18.5383 |
| MemoryGraph · recall | 57.26% | 43.75% | 0.5812 | 155.9041 | 431.0309 |
| LLM-KG · SQLite basic query | 79.10% | 67.08% | 0.8279 | 1.1607 | 1.6022 |

## long

| Engine | Recall@5 | All@5 | MRR@5 | p50 ms | p95 ms |
|---|---:|---:|---:|---:|---:|
| LLM-KG · cosine | 77.83% | 60.00% | 0.8390 | 0.0242 | 0.0244 |
| EdgeQuake · memory | 77.83% | 60.00% | 0.8390 | 0.0745 | 0.0789 |
| LightRAG · NanoVectorDB | 77.83% | 60.00% | 0.8390 | 0.0830 | 0.1631 |
| Microsoft GraphRAG · LanceDB | 77.83% | 60.00% | 0.8390 | 2.0922 | 2.8114 |
| LLM-KG · lexical + rerank | 74.60% | 52.50% | 0.8546 | 0.0886 | 0.1265 |
| LLM-KG · hybrid + rerank | 76.79% | 55.00% | 0.8588 | 0.1244 | 0.1735 |
| Graphiti · Relate + RRF | 74.08% | 52.50% | 0.8542 | 110.9568 | 139.6445 |
| Hindsight · pgvector + text + RRF | 70.62% | 50.00% | 0.7137 | 11.3846 | 20.7274 |
| MemoryGraph · recall | 36.25% | 20.00% | 0.4238 | 146.9590 | 224.7513 |
| LLM-KG · SQLite basic query | 76.17% | 56.25% | 0.8525 | 1.3499 | 1.6786 |

## topo

| Engine | Recall@5 | All@5 | MRR@5 | p50 ms | p95 ms |
|---|---:|---:|---:|---:|---:|
| LLM-KG · cosine | 88.75% | 78.75% | 0.9031 | 0.0504 | 0.0525 |
| EdgeQuake · memory | 88.75% | 78.75% | 0.9031 | 0.1577 | 0.1671 |
| LightRAG · NanoVectorDB | 88.75% | 78.75% | 0.9031 | 0.0874 | 0.1492 |
| Microsoft GraphRAG · LanceDB | 88.75% | 78.75% | 0.9031 | 2.2774 | 3.1482 |
| LLM-KG · lexical + rerank | 83.12% | 70.00% | 0.8760 | 0.1399 | 0.1921 |
| LLM-KG · hybrid + rerank | 88.12% | 77.50% | 0.8885 | 0.2281 | 0.3003 |
| Graphiti · Relate + RRF | 82.50% | 66.25% | 0.8098 | 77.9129 | 153.3247 |
| Hindsight · pgvector + text + RRF | 83.75% | 70.00% | 0.8504 | 6.7305 | 14.6539 |
| MemoryGraph · recall | 62.50% | 42.50% | 0.6444 | 323.3322 | 467.2947 |
| LLM-KG · SQLite basic query | 84.38% | 72.50% | 0.9010 | 1.2229 | 1.5993 |

## medical

| Engine | Recall@5 | All@5 | MRR@5 | p50 ms | p95 ms |
|---|---:|---:|---:|---:|---:|
| LLM-KG · cosine | 75.94% | 72.50% | 0.6942 | 0.0818 | 0.0851 |
| EdgeQuake · memory | 75.94% | 72.50% | 0.6942 | 0.2566 | 0.2832 |
| LightRAG · NanoVectorDB | 75.94% | 72.50% | 0.6942 | 0.0995 | 0.1623 |
| Microsoft GraphRAG · LanceDB | 75.94% | 72.50% | 0.6942 | 2.2311 | 3.2004 |
| LLM-KG · lexical + rerank | 74.90% | 71.25% | 0.6942 | 0.0526 | 0.0761 |
| LLM-KG · hybrid + rerank | 76.15% | 72.50% | 0.6967 | 0.1431 | 0.1690 |
| Graphiti · Relate + RRF | 75.94% | 72.50% | 0.6717 | 22.3943 | 166.7322 |
| Hindsight · pgvector + text + RRF | 73.65% | 68.75% | 0.6765 | 4.7535 | 12.9045 |
| MemoryGraph · recall | 73.02% | 68.75% | 0.6754 | 111.9523 | 176.8818 |
| LLM-KG · SQLite basic query | 76.77% | 72.50% | 0.7302 | 0.7360 | 0.9066 |
