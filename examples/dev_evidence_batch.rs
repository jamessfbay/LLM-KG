//! Development only: label-free FinQA pages to NOX observations, one per line.
#[allow(dead_code)]
#[path = "../src/bin/kg-evidence-probe.rs"]
mod evidence;
#[allow(dead_code)]
#[path = "numeric_report.rs"]
mod numeric;

use anyhow::{Context, Result, ensure};
use llm_kg::ReportPassage;
use serde::Deserialize;
use serde_json::Value;
use std::io::{self, BufRead, Write};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    question: String,
    pre_text: Vec<String>,
    post_text: Vec<String>,
    table: Vec<Vec<String>>,
}

fn observe(line: &str) -> Result<Value> {
    ensure!(line.trim_start().starts_with('{'), "expected a page object");
    let page: Page = serde_json::from_str(line)?;
    let mut passages: Vec<_> = page
        .pre_text
        .iter()
        .chain(&page.post_text)
        .enumerate()
        .map(|(i, text)| ReportPassage {
            id: format!("text_{i}"),
            text: text.clone(),
            header: None,
        })
        .collect();
    // Some("") marks table_0 as a table passage without giving it a search hint.
    let mut header = String::new();
    for (i, cells) in page.table.iter().enumerate() {
        let text = cells.join(" ");
        let hint = header.clone();
        if i == 0 {
            header = text.clone();
        }
        passages.push(ReportPassage {
            id: format!("table_{i}"),
            text,
            header: Some(hint),
        });
    }
    let prepared = numeric::Prepared::new(&passages)?;
    let (_, numeric) = prepared.rank(&page.question);
    evidence::probe(evidence::Request {
        question: page.question,
        before: page.pre_text,
        after: page.post_text,
        table: page.table,
        ranked: numeric.into_iter().map(str::to_owned).collect(),
    })
}

fn main() -> Result<()> {
    let mut out = io::stdout().lock();
    for (i, line) in io::stdin().lock().lines().enumerate() {
        let observation = observe(&line?).with_context(|| format!("line {}", i + 1))?;
        writeln!(out, "{observation}")?;
    }
    Ok(())
}
