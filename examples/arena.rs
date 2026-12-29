//! Offline, in-process, retrieval-only comparison. See benchmarks/README.md.
use llm_kg::{PassageIndex, VectorIndex};
use serde::Deserialize;
use std::{fs, time::Instant};
#[derive(Deserialize)]
struct Input {
    texts: Vec<String>,
    queries: Vec<String>,
    vectors: Vec<Vec<f32>>,
    qv: Vec<Vec<f32>>,
}
fn main() -> anyhow::Result<()> {
    for name in std::env::args().skip(1) {
        let data: Input = serde_json::from_slice(&fs::read(format!("{name}.input"))?)?;
        let index = VectorIndex::new(data.vectors)?;
        let passages = PassageIndex::new(&data.texts);
        let dir = tempfile::tempdir()?;
        let mut settings = llm_kg::Settings::from_env(Some(dir.path().into()))?;
        settings.llm_provider = "mock".into();
        settings.database_url = None;
        let rows:Vec<llm_kg::Evidence>=data.texts.iter().enumerate().map(|(i,text)|serde_json::from_value(serde_json::json!({"id":i.to_string(),"source_id":i.to_string(),"quote":text,"confidence":1.}))).collect::<Result<_,_>>()?;
        settings.store().upsert(&rows)?;
        settings.store().refresh_index()?;
        for mode in ["dense", "hybrid", "bm25", "sqlite"] {
            let mut ms = vec![];
            let mut ids = vec![];
            for i in 0..4 {
                for (q, v) in
                    data.queries
                        .iter()
                        .zip(&data.qv)
                        .take(if i == 0 { 5 } else { usize::MAX })
                {
                    let t = Instant::now();
                    let results: Vec<_> = if mode == "sqlite" {
                        settings
                            .query_knowledge(q, 5, "basic", false)?
                            .hits
                            .into_iter()
                            .map(|h| h.id)
                            .collect()
                    } else if mode == "dense" {
                        index
                            .nearest(v, 5)?
                            .into_iter()
                            .map(|(id, _)| id.to_string())
                            .collect()
                    } else {
                        let dense = if mode == "hybrid" {
                            index.nearest(v, 32)?
                        } else {
                            vec![]
                        };
                        passages
                            .search(q, &dense, 5)
                            .into_iter()
                            .map(|(id, _)| id.to_string())
                            .collect()
                    };
                    if i != 0 {
                        ms.push(t.elapsed().as_secs_f64() * 1000.);
                    }
                    if i == 1 {
                        ids.push(results);
                    }
                }
            }
            fs::write(
                format!("{name}.{mode}.out"),
                serde_json::to_vec(&serde_json::json!({"ms":ms,"ids":ids}))?,
            )?;
        }
    }
    Ok(())
}
