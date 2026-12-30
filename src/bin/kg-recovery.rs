//! Batch-only, page-local retrieval features. No labels or issuer IDs on the wire.
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::collections::HashSet;
use std::io::{self, BufRead, Write};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    question: String,
    before: Vec<String>,
    after: Vec<String>,
    table: Vec<Vec<String>>,
    ranked: Vec<String>,
}

fn tokens(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
}

fn candidates(p: Page) -> Result<Vec<(String, Vec<&'static str>)>> {
    let q = p.question.to_lowercase();
    ensure!(!q.trim().is_empty(), "empty question");
    let terms: HashSet<_> = tokens(&q)
        .filter(|w| {
            w.len() >= 3
                && !matches!(
                    *w,
                    "the"
                        | "and"
                        | "for"
                        | "was"
                        | "what"
                        | "how"
                        | "from"
                        | "were"
                        | "that"
                        | "between"
                        | "percent"
                        | "percentage"
                        | "year"
                        | "years"
                        | "much"
                        | "company"
                )
        })
        .collect();
    let ratio = tokens(&q).any(|w| {
        matches!(
            w,
            "ratio" | "percentage" | "percent" | "portion" | "fraction"
        )
    }) || q.contains('%');
    let change = tokens(&q).any(|w| {
        matches!(
            w,
            "change" | "difference" | "increase" | "decrease" | "growth"
        )
    });
    let prose = p.before.len() + p.after.len();
    let hits: HashSet<_> = p.ranked.iter().map(String::as_str).collect();
    ensure!(
        hits.len() == p.ranked.len() && hits.len() <= 5,
        "invalid ranks"
    );
    let docs: Vec<_> = p
        .before
        .iter()
        .chain(&p.after)
        .enumerate()
        .map(|(i, s)| (format!("text_{i}"), s.to_lowercase()))
        .chain(
            p.table
                .iter()
                .enumerate()
                .map(|(i, row)| (format!("table_{i}"), row.join(" ").to_lowercase())),
        )
        .collect();
    let mut seen = HashSet::new();
    let mut selected = 0;
    let mut rows = 0;
    for (i, (id, body)) in docs.iter().enumerate() {
        if hits.contains(id.as_str()) {
            selected += 1;
            rows += usize::from(i > prose);
            seen.extend(tokens(body).filter(|w| terms.contains(w)));
        }
    }
    ensure!(selected == hits.len(), "rank outside page");
    let mut result = Vec::new();
    let mut matched = HashSet::new();
    for (i, (id, body)) in docs.iter().enumerate() {
        if hits.contains(id.as_str()) || body.trim().is_empty() {
            continue;
        }
        let table = i >= prose;
        let mut total = false;
        let mut numbers = 0;
        matched.clear();
        for w in tokens(body) {
            total |= w == "total";
            if w.bytes().all(|b| b.is_ascii_digit()) {
                numbers += 1;
            }
            if terms.contains(w) {
                matched.insert(w);
            }
        }
        let adjacent = [i.checked_sub(1), i.checked_add(1)]
            .into_iter()
            .flatten()
            .any(|k| {
                (k >= prose) == table && docs.get(k).is_some_and(|(s, _)| hits.contains(s.as_str()))
            });
        let new = matched.difference(&seen).count();
        let lexical = matched.iter().any(|w| w.chars().any(char::is_alphabetic));
        let mut features = Vec::new();
        for (flag, name) in [
            (table, "table"),
            (i == prose, "header"),
            (i + 1 == p.before.len(), "lead"),
            (!table && i == p.before.len(), "after"),
            (i + 1 == docs.len() && table, "last_row"),
            (total, "total"),
            (table && total, "table_total"),
            (total && ratio, "ratio_total"),
            (adjacent, "adjacent"),
            (adjacent && table, "adjacent_row"),
            (rows == 0, "no_rows"),
            (rows >= 3, "dense"),
            (rows >= 3 && !table, "dense_text"),
            (rows == 1 && table, "single_row_table"),
            (rows == 0 && table, "no_row_table"),
            (change, "change"),
            (change && table, "change_table"),
            (ratio, "ratio"),
            (numbers > 0, "numeric"),
            (numbers >= 3, "many_numbers"),
            (body.contains('%'), "percent"),
            (lexical, "lexical"),
            (table && lexical, "row_word"),
            (matched.len() >= 2, "two_matches"),
            (matched.len() >= 3, "three_matches"),
            (new > 0, "novel"),
            (new > 1, "two_novel"),
            (new > 0 && table, "novel_table"),
            (
                matched
                    .iter()
                    .any(|w| matches!(w.parse::<u16>(), Ok(1900..=2099))),
                "year",
            ),
            (body.len() >= 120, "long"),
            (body.len() >= 300, "very_long"),
        ] {
            if flag {
                features.push(name);
            }
        }
        result.push((id.clone(), features));
    }
    Ok(result)
}

fn main() -> Result<()> {
    let mut out = io::BufWriter::new(io::stdout().lock());
    for line in io::stdin().lock().lines() {
        let rows = candidates(serde_json::from_str(&line?)?)?;
        serde_json::to_writer(&mut out, &rows)?;
        writeln!(out)?;
    }
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn separates_text_and_table_neighbors() {
        let data = json!({"question":"What percentage of sales in 2023?", "before":["Sales in USD"," "],"after":["Sales"],
            "table":[["2023"],["Total sales","14"],["Expense","4"]],"ranked":["text_2","table_2"]});
        let rows = candidates(serde_json::from_value(data.clone()).unwrap()).unwrap();
        assert_eq!(
            rows.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(),
            ["text_0", "table_0", "table_1"]
        );
        assert!(!rows[1].1.contains(&"adjacent"));
        for flag in ["adjacent_row", "ratio_total", "row_word"] {
            assert!(rows[2].1.contains(&flag));
        }
        let mut invalid = data.clone();
        invalid["gold_inds"] = json!([]);
        assert!(serde_json::from_value::<Page>(invalid).is_err());
        for ids in [json!(["table_2", "table_2"]), json!(["text_3"])] {
            let mut invalid = data.clone();
            invalid["ranked"] = ids;
            assert!(candidates(serde_json::from_value(invalid).unwrap()).is_err());
        }
    }
}
