//! Local JSONL process: one immutable ordered document snapshot, many question batches.
#[allow(dead_code)]
#[path = "numeric_report.rs"]
mod numeric;

use anyhow::{Result, ensure};
use llm_kg::ReportPassage;
use numeric::Prepared;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::io::{self, BufRead, Write};
use std::thread;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    snapshot: String,
    questions: Vec<(usize, String)>,
}

// Contiguous ranges avoid shared writes and preserve the original order.
fn parallel<T: Sync, U: Send>(
    items: &[T],
    workers: usize,
    f: impl Fn(&T) -> Result<U> + Sync,
) -> Result<Vec<U>> {
    ensure!(
        !items.is_empty() && items.len() <= 65536,
        "invalid batch size"
    );
    thread::scope(|scope| {
        let threads: Vec<_> = items
            .chunks(items.len().div_ceil(workers))
            .map(|part| scope.spawn(|| part.iter().map(&f).collect::<Result<Vec<_>>>()))
            .collect();
        let mut output = Vec::with_capacity(items.len());
        for task in threads {
            output.extend(
                task.join()
                    .map_err(|_| anyhow::anyhow!("worker failed"))??,
            );
        }
        Ok(output)
    })
}

fn main() -> Result<()> {
    let workers = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "4".into())
        .parse::<usize>()?;
    ensure!((1..=16).contains(&workers), "expected 1-16 workers");
    let mut input = io::stdin().lock().lines();
    let mut out = io::BufWriter::new(io::stdout().lock());
    let (snapshot, pages) = {
        let line = input
            .next()
            .ok_or_else(|| anyhow::anyhow!("missing snapshot"))??;
        let pages: Vec<Vec<ReportPassage>> = serde_json::from_str(&line)?;
        let snapshot = format!("{:x}", Sha256::digest(line.as_bytes()));
        (
            snapshot,
            parallel(&pages, workers, |page| Prepared::new(page))?,
        )
    };
    writeln!(out, "{}", json!({"snapshot":snapshot,"pages":pages.len()}))?;
    out.flush()?;
    for line in input {
        let batch: Batch = serde_json::from_str(&line?)?;
        ensure!(batch.snapshot == snapshot, "wrong snapshot");
        let ranks = parallel(&batch.questions, workers, |(idx, question)| {
            let page = pages
                .get(*idx)
                .ok_or_else(|| anyhow::anyhow!("invalid page"))?;
            Ok(page.rank(question).1)
        })?;
        serde_json::to_writer(&mut out, &json!({"snapshot":snapshot,"ranks":ranks}))?;
        writeln!(out)?;
        out.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordered_and_all_or_nothing() {
        let values: Vec<_> = (0..79).collect();
        for workers in [1, 4, 16] {
            assert_eq!(parallel(&values, workers, |x| Ok(*x)).unwrap(), values);
            assert!(
                parallel(&values, workers, |x| {
                    ensure!(*x != 12, "failure");
                    Ok(*x)
                })
                .is_err()
            );
        }
    }
}
