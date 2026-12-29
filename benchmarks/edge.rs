use edgequake_storage::{MemoryVectorStorage, VectorStorage};
use serde_json::Value;
use std::{fs, time::Instant};
#[tokio::main(flavor = "current_thread")]
async fn main() {
    for name in std::env::args().skip(1) {
        let data: Value =
            serde_json::from_slice(&fs::read(format!("{name}.input")).unwrap()).unwrap();
        let vs: Vec<Vec<f32>> = serde_json::from_value(data["vectors"].clone()).unwrap();
        let qs: Vec<Vec<f32>> = serde_json::from_value(data["qv"].clone()).unwrap();
        let db = MemoryVectorStorage::new("test", vs[0].len());
        db.upsert(
            &vs.into_iter()
                .enumerate()
                .map(|(i, v)| (i.to_string(), v, Value::Null))
                .collect::<Vec<_>>(),
        )
        .await
        .unwrap();
        let mut ms = vec![];
        let mut ids = vec![];
        for i in 0..4 {
            for v in qs.iter().take(if i == 0 { 5 } else { usize::MAX }) {
                let t = Instant::now();
                let results: Vec<_> = db
                    .query(v, 5, None)
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|r| r.id)
                    .collect();
                if i != 0 {
                    ms.push(t.elapsed().as_secs_f64() * 1000.);
                }
                if i == 1 {
                    ids.push(results);
                }
            }
        }
        fs::write(
            format!("{name}.edge.out"),
            serde_json::to_vec(&serde_json::json!({"ms":ms,"ids":ids})).unwrap(),
        )
        .unwrap();
    }
}
