//! Read-only report-local gap detection. No gold, scores, or answer fields accepted.
use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::io::{self, BufRead};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    pub(crate) question: String,
    pub(crate) before: Vec<String>,
    pub(crate) after: Vec<String>,
    pub(crate) table: Vec<Vec<String>>,
    pub(crate) ranked: Vec<String>,
}

fn terms(s: &str) -> BTreeSet<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|x| {
            x.len() >= 4
                && !matches!(
                    x.as_str(),
                    "what"
                        | "from"
                        | "that"
                        | "were"
                        | "much"
                        | "have"
                        | "with"
                        | "which"
                        | "this"
                        | "between"
                        | "percent"
                        | "percentage"
                        | "change"
                        | "year"
                        | "years"
                        | "does"
                        | "than"
                        | "company"
                        | "amount"
                )
        })
        .collect()
}

pub(crate) fn probe(r: Request) -> Result<Value> {
    ensure!(!r.question.trim().is_empty(), "Missing question");
    let mut docs = Vec::new();
    for (i, s) in r.before.iter().chain(&r.after).enumerate() {
        docs.push((format!("text_{i}"), s.clone()));
    }
    for (i, row) in r.table.iter().enumerate() {
        docs.push((format!("table_{i}"), row.join(" ")));
    }
    let index: HashMap<_, _> = docs
        .iter()
        .enumerate()
        .map(|(i, (id, _))| (id, i))
        .collect();
    let hits: BTreeSet<_> = r.ranked.iter().collect();
    ensure!(
        hits.len() == r.ranked.len()
            && hits.len() <= 5
            && hits.iter().all(|id| index.contains_key(id)),
        "Invalid shortlist"
    );
    let table_hit = |s: &str| s.starts_with("table_") && s != "table_0";
    let rows = r.ranked.iter().filter(|k| table_hit(k)).count();
    let wanted = terms(&r.question);
    let ratio = r
        .question
        .to_lowercase()
        .split(|c: char| !c.is_alphabetic())
        .any(|term| {
            matches!(
                term,
                "percent" | "percentage" | "portion" | "proportion" | "ratio" | "fraction"
            )
        })
        || r.question.contains('%');
    let mut seen = BTreeSet::new();
    for id in &hits {
        seen.extend(terms(&docs[index[id]].1));
    }
    let missing: BTreeSet<_> = wanted.difference(&seen).cloned().collect();
    let year_gap = missing
        .iter()
        .any(|s| matches!(s.parse::<u16>(), Ok(1900..=2099)));
    let lead = r
        .before
        .len()
        .checked_sub(1)
        .filter(|&i| !r.before[i].trim().is_empty())
        .map(|i| format!("text_{i}"))
        .filter(|id| !hits.contains(id));
    let mut best = (0, None);
    let mut total = None;
    let mut adjacent = None;
    for (i, (id, body)) in docs.iter().enumerate() {
        if hits.contains(id) || body.trim().is_empty() {
            continue;
        }
        let words = terms(body);
        let score = words.intersection(&missing).count() * 3 + words.intersection(&wanted).count();
        if score > best.0 {
            best = (score, Some(id))
        }
        if table_hit(id) && words.contains("total") && total.is_none() {
            total = Some(id)
        }
        if table_hit(id)
            && adjacent.is_none()
            && hits
                .iter()
                .any(|hit| table_hit(hit) && index[hit].abs_diff(i) == 1)
        {
            adjacent = Some(id);
        }
    }
    let context_gap = rows > 0 && lead.is_some();
    let total_gap = wanted.contains("total") && !seen.contains("total") && total.is_some();
    let group = if total_gap {
        "total"
    } else if context_gap && rows >= 3 {
        "row_heavy"
    } else if context_gap {
        "mixed"
    } else if year_gap {
        "year"
    } else if rows > 0 {
        "row"
    } else {
        "prose"
    };
    Ok(
        json!({"ranked":r.ranked,"group":group,"table_rows":rows,"ratio":ratio,
        "gaps":{"context":context_gap,"year":year_gap,"total":total_gap,"missing_terms":missing.len()},
        "options":{"lead":lead,"total":total,"lexical":best.1,"adjacent":adjacent}}),
    )
}
fn main() -> Result<()> {
    for line in io::stdin().lock().lines() {
        println!("{}", probe(serde_json::from_str(&line?)?)?);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn input() -> Request {
        Request {
            question: "Total revenue in 2023".into(),
            before: vec!["USD millions".into()],
            after: vec![],
            table: vec![
                vec!["2023".into()],
                vec!["income".into()],
                vec!["Total revenue".into()],
            ],
            ranked: vec!["table_1".into()],
        }
    }
    #[test]
    fn ratio_not_substring() {
        let mut r = input();
        r.question = "operational expenses".into();
        assert_eq!(probe(r).unwrap()["ratio"], false);
        let mut r = input();
        r.question = "Expense Ratio".into();
        assert_eq!(probe(r).unwrap()["ratio"], true);
    }
    #[test]
    fn diagnoses_without_replacing_hits() {
        let p = probe(input()).unwrap();
        assert_eq!(p["options"]["lead"], "text_0");
        assert_eq!(p["options"]["total"], "table_2");
        assert_eq!(p["gaps"]["year"], true);
        assert_eq!(p["ranked"], json!(["table_1"]));
    }
    #[test]
    fn rejects_invalid_shortlists() {
        let mut x = input();
        x.ranked.push("table_1".into());
        assert!(probe(x).is_err());
        let mut x = input();
        x.ranked.push("text_-1".into());
        assert!(probe(x).is_err());
    }
}
