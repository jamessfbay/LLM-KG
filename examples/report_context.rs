//! Optional JSONL postprocessor for top-five evidence from a single report page.
//! All structure is supplied by the document parser; no scores or labels required.
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::collections::HashSet;
use std::io::{self, BufRead};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Table {
    header_id: String,
    row_ids: Vec<String>,
    lead_in_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    prose_ids: Vec<String>,
    tables: Vec<Table>,
    ranked: Vec<String>,
}

fn contextualize(mut page: Page) -> Result<Vec<String>> {
    let mut ids = HashSet::new();
    for id in page.prose_ids.iter().chain(
        page.tables
            .iter()
            .flat_map(|table| std::iter::once(&table.header_id).chain(&table.row_ids)),
    ) {
        ensure!(
            !id.trim().is_empty() && ids.insert(id),
            "Invalid or duplicate passage ID"
        );
    }
    let mut seen = HashSet::new();
    ensure!(
        page.ranked.len() <= 5
            && page
                .ranked
                .iter()
                .all(|id| ids.contains(id) && seen.insert(id)),
        "Expected up to five distinct page-local IDs"
    );
    let mut matched = Vec::new();
    for table in &page.tables {
        if let Some(lead) = &table.lead_in_id {
            ensure!(
                page.prose_ids.contains(lead),
                "Lead-in must be page-local prose"
            );
        }
        if table.row_ids.iter().any(|id| seen.contains(id)) {
            matched.push(table);
        }
    }
    // No guessing across tables. Protect all row and header hits and the top four.
    if let [table] = matched.as_slice()
        && let Some(lead) = &table.lead_in_id
        && !seen.contains(lead)
        && page.ranked.len() == 5
        && page.prose_ids.contains(&page.ranked[4])
    {
        page.ranked[4] = lead.clone();
    }
    Ok(page.ranked)
}

fn main() -> Result<()> {
    for line in io::stdin().lock().lines() {
        let page = serde_json::from_str(&line?)?;
        println!("{}", serde_json::to_string(&contextualize(page)?)?);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(ids: &[&str]) -> Page {
        serde_json::from_value(serde_json::json!({
            "ranked":ids, "prose_ids":["units","a","b","c","d"],
            "tables":[{"header_id":"h","row_ids":["r"],"lead_in_id":"units"},
                      {"header_id":"h2","row_ids":["r2"]}]
        }))
        .unwrap()
    }

    #[test]
    fn recovers_lead_in_once() {
        let result = contextualize(sample(&["r", "h", "a", "b", "c"])).unwrap();
        assert_eq!(result, ["r", "h", "a", "b", "units"]);
        assert_eq!(
            contextualize(sample(&["r", "h", "a", "b", "units"])).unwrap(),
            result
        );
    }

    #[test]
    fn leaves_protected_and_ambiguous_results_unchanged() {
        for ids in [
            &["a", "b", "c", "h", "d"][..],
            &["r", "a", "b", "c", "h"],
            &["h", "a", "b", "c", "r"],
            &["r", "a", "b", "c"],
            &["r", "r2", "a", "b", "c"],
            &["r2", "a", "b", "c", "d"],
            &["units", "r", "a", "b", "c"],
            &[],
        ] {
            assert_eq!(contextualize(sample(ids)).unwrap(), ids);
        }
    }

    #[test]
    fn rejects_bad_references() {
        assert!(contextualize(sample(&["r", "r"])).is_err());
        assert!(contextualize(sample(&["missing"])).is_err());
        let mut page = sample(&["r"]);
        page.tables[0].lead_in_id = Some("other-page".into());
        assert!(contextualize(page).is_err());
        let mut page = sample(&["h"]);
        page.tables[1].row_ids.push("h".into());
        assert!(contextualize(page).is_err());
    }
}
