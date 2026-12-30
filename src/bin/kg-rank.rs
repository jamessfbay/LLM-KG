//! Read-only page ranking. Input is the same label-free JSONL as numeric_report.
use anyhow::{Result, ensure};
use llm_kg::ReportPassage;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, Write};

const WIDTH: usize = 30;
type Features = [usize; WIDTH];

fn tokens(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
}

fn important(t: &str) -> bool {
    t.len() >= 2
        && !matches!(
            t,
            "what"
                | "were"
                | "the"
                | "of"
                | "how"
                | "in"
                | "to"
                | "did"
                | "and"
                | "from"
                | "was"
                | "for"
                | "by"
                | "with"
                | "on"
                | "as"
                | "is"
                | "are"
                | "that"
                | "does"
                | "at"
                | "it"
                | "an"
                | "between"
                | "much"
        )
}

fn year(t: &str) -> bool {
    t.len() == 4 && matches!(t.parse::<u16>(), Ok(1900..=2099))
}

fn features(question: &str, rows: &[ReportPassage]) -> Result<Vec<Features>> {
    let mut ids = HashSet::new();
    ensure!(
        !question.trim().is_empty()
            && !rows.is_empty()
            && rows
                .iter()
                .all(|r| !r.id.trim().is_empty() && ids.insert(&r.id)),
        "invalid page"
    );
    let q = question.to_lowercase();
    let words: Vec<_> = tokens(&q).filter(|t| important(t)).collect();
    let query: HashSet<_> = words.iter().copied().collect();
    let ratio = q.contains('%')
        || words
            .iter()
            .any(|s| matches!(*s, "ratio" | "percentage" | "percent" | "proportion"));
    let change = words.iter().any(|s| {
        matches!(
            *s,
            "growth" | "change" | "increase" | "decrease" | "difference"
        )
    });
    let bodies: Vec<_> = rows.iter().map(|r| r.text.to_lowercase()).collect();
    let mut freq = HashMap::new();
    let mut matches = Vec::new();
    let mut data = Vec::new();
    let table_count = rows
        .iter()
        .filter(|r| r.header.as_ref().is_some_and(|v| !v.is_empty()))
        .count();
    for (i, (body, row)) in bodies.iter().zip(rows).enumerate() {
        let table = row.header.as_ref().is_some_and(|v| !v.is_empty());
        let mut present = HashSet::new();
        let mut nums = 0;
        let mut dates = 0;
        let mut count = 0;
        let mut pairs = 0;
        let mut last = None;
        for word in tokens(body) {
            count += 1;
            if word.as_bytes()[0].is_ascii_digit() {
                if year(word) {
                    dates += 1;
                } else {
                    nums += 1;
                }
            }
            if !important(word) {
                continue;
            }
            if query.contains(word) {
                if present.insert(word) {
                    *freq.entry(word).or_insert(0usize) += 1;
                }
                if let Some(prev) = last {
                    pairs += usize::from(words.windows(2).any(|w| w == [prev, word]));
                }
            }
            last = Some(word);
        }
        let header = row.header.as_deref().unwrap_or_default().to_lowercase();
        let heading = tokens(&header).filter(|t| query.contains(t)).count();
        let years = present.iter().filter(|t| year(t)).count();
        data.push([
            usize::from(table),
            usize::from(row.id == "table_0"),
            usize::from(body.contains("total")),
            usize::from(body.contains('%')),
            usize::from(body.contains('$')),
            nums,
            dates,
            count,
            present.len(),
            present.len() - years,
            years,
            heading,
            pairs,
            query.len(),
            query.iter().filter(|t| year(t)).count(),
            usize::from(ratio),
            usize::from(change),
            table_count,
            rows.len(),
            i,
            rows.len() - 1 - i,
            usize::from(body.contains("million")),
            usize::from(body.contains("billion")),
            usize::from(body.contains("thousand")),
            0,
            0,
            0,
            0,
            0,
            0,
        ]);
        matches.push(present);
    }
    let mut best = [0; 2];
    for (f, hit) in data.iter_mut().zip(matches) {
        f[24] = hit.iter().map(|t| 100 / freq[t]).sum();
        f[25] = hit.iter().filter(|t| !year(t)).map(|t| 100 / freq[t]).sum();
        f[26] = 100 * f[8] / f[7].max(1);
        best[f[0]] = best[f[0]].max(f[25]);
    }
    for i in 0..data.len() {
        data[i][27] = best[1 - data[i][0]];
        data[i][28] = best[data[i][0]] - data[i][25];
        data[i][29] = [i.checked_sub(1), i.checked_add(1)]
            .into_iter()
            .flatten()
            .filter_map(|j| data.get(j))
            .filter(|v| v[0] == data[i][0])
            .map(|v| v[25])
            .max()
            .unwrap_or(0);
    }
    Ok(data)
}

// A bounded, data-only tree format. Reject invalid child links before traversal.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    version: u32,
    trees: Vec<Vec<(i32, f64, i32, i32)>>,
}

impl Model {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1 && (1..=256).contains(&self.trees.len()),
            "invalid model"
        );
        for tree in &self.trees {
            ensure!((1..=511).contains(&tree.len()), "invalid tree size");
            for (i, &(feature, value, left, right)) in tree.iter().enumerate() {
                let leaf = feature == -1 && left == -1 && right == -1;
                let split = (0..WIDTH as i32).contains(&feature)
                    && [left, right]
                        .iter()
                        .all(|&n| n > i as i32 && n < tree.len() as i32);
                ensure!(value.is_finite() && (leaf || split), "invalid tree node");
            }
        }
        Ok(())
    }

    fn score(&self, f: &Features) -> f64 {
        self.trees
            .iter()
            .map(|tree| {
                let mut next = 0;
                loop {
                    let (col, v, l, r) = tree[next];
                    if col == -1 {
                        break v;
                    }
                    next = if f[col as usize] as f64 <= v { l } else { r } as usize;
                }
            })
            .sum()
    }
}

fn main() -> Result<()> {
    let arg = std::env::args()
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("expected --features or model.json"))?;
    let model = if arg == "--features" {
        None
    } else {
        let m: Model = serde_json::from_slice(&std::fs::read(arg)?)?;
        m.validate()?;
        Some(m)
    };
    let mut out = io::BufWriter::new(io::stdout().lock());
    for line in io::stdin().lock().lines() {
        let (q, rows): (String, Vec<ReportPassage>) = serde_json::from_str(&line?)?;
        let data = features(&q, &rows)?;
        if let Some(m) = &model {
            let mut order: Vec<_> = data
                .iter()
                .enumerate()
                .filter(|(i, _)| !rows[*i].text.trim().is_empty())
                .map(|(i, f)| (i, m.score(f)))
                .collect();
            order.sort_by(|a, b| b.1.total_cmp(&a.1));
            let top: Vec<_> = order.iter().take(5).map(|(i, _)| &rows[*i].id).collect();
            serde_json::to_writer(&mut out, &top)?;
        } else {
            serde_json::to_writer(&mut out, &data)?;
        }
        writeln!(out)?;
    }
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_cycle_and_invalid_column() {
        for (col, child) in [(0, 0), (30, 1), (1, 2)] {
            assert!(
                Model {
                    version: 1,
                    trees: vec![vec![(col, 0., child, 1), (-1, 1., -1, -1)]]
                }
                .validate()
                .is_err()
            );
        }
    }

    #[test]
    fn source_matching_does_not_turn_headers_into_values() {
        let rows:Vec<ReportPassage>=serde_json::from_str(r#"[{"id":"a","text":"Total sales 42","header":"2022"},{"id":"b","text":"Other 2022"}]"#).unwrap();
        let x = features("sales in 2022", &rows).unwrap();
        assert_eq!((x[0][10], x[0][11], x[0][5]), (0, 1, 1));
        assert_eq!(x[1][10], 1);
        assert!(features(" ", &rows).is_err());
    }
}
