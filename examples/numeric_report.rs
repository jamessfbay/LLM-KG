//! Opt-in numeric question retrieval. JSONL input: [question, passages].
use anyhow::Result;
use llm_kg::{ReportIndex, ReportPassage};
use serde_json::json;
use std::collections::HashSet;
use std::io::{self, BufRead};

// A date in a column heading isn't itself a reported value.
fn has_value(text: &str, data_row: bool) -> bool {
    // In a table cell even a year-like integer may be a quantity.
    text.split(|c: char| !c.is_ascii_digit()).any(|digits| {
        !digits.is_empty()
            && (data_row || digits.len() != 4 || !matches!(digits.parse::<u16>(), Ok(1900..=2099)))
    })
}

pub(crate) struct Prepared {
    index: ReportIndex,
    values: HashSet<String>,
}

impl Prepared {
    pub(crate) fn new(passages: &[ReportPassage]) -> Result<Self> {
        let index = ReportIndex::new(passages)?;
        let values = passages
            .iter()
            .filter(|row| {
                has_value(
                    &row.text,
                    row.header.as_ref().is_some_and(|h| !h.trim().is_empty()),
                )
            })
            .map(|row| row.id.clone())
            .collect();
        Ok(Self { index, values })
    }

    pub(crate) fn rank(&self, question: &str) -> (Vec<&str>, Vec<&str>) {
        let baseline = self.index.search(question, 5);
        let mut pool = baseline.clone();
        for id in self.index.search(question, 12) {
            if !pool.contains(&id) {
                pool.push(id);
            }
        }
        // Stable rerank: preserve original order within each group and never
        // add unmatched rows just to fill the budget.
        pool.sort_by_key(|id| !self.values.contains(*id));
        pool.truncate(baseline.len());
        (baseline, pool)
    }
}

fn retrieve(question: &str, passages: &[ReportPassage]) -> Result<serde_json::Value> {
    let prepared = Prepared::new(passages)?;
    let (baseline, pool) = prepared.rank(question);
    Ok(json!({"baseline": baseline, "numeric": pool}))
}

fn main() -> Result<()> {
    for line in io::stdin().lock().lines() {
        let (query, rows): (String, Vec<ReportPassage>) = serde_json::from_str(&line?)?;
        println!("{}", retrieve(&query, &rows)?);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_not_years() {
        assert!(!has_value("revenue in 2022", false));
        assert!(has_value("2022: (0.42)%", false));
        assert!(has_value("9,412", false));
        assert!(has_value("shares 1951 1945", true));
    }

    #[test]
    fn bounded_stable_and_no_unrelated_fill() {
        let rows: Vec<ReportPassage> = serde_json::from_value(json!([
            {"id":"a","text":"sales notes"},
            {"id":"b","text":"sales 2019"},
            {"id":"c","text":"sales 23"},
            {"id":"d","text":"costs 44"}
        ]))
        .unwrap();
        let pair = retrieve("sales", &rows).unwrap();
        assert_eq!(pair["numeric"][0], "c");
        assert_eq!(pair["numeric"].as_array().unwrap().len(), 3);
        assert_eq!(retrieve("profits", &rows).unwrap()["numeric"], json!([]));
    }
}
