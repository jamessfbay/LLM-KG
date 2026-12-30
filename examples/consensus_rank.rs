//! Development-only fusion of three offline path rankings.
use anyhow::{Result, ensure};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::io::{self, Write};

const LIMIT: usize = 5;
const K: u64 = 60;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    lexical: Vec<String>,
    hybrid: Vec<String>,
    structure: Vec<String>,
}

#[derive(Serialize)]
struct Rankings<'a> {
    rrf: Vec<&'a str>,
    anchor: Vec<&'a str>,
}

fn valid_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    let drive = bytes.get(1) == Some(&b':') && bytes[0].is_ascii_alphabetic();
    !drive
        && !path.contains('\\')
        && !path.contains(char::is_control)
        && path
            .split('/')
            .all(|part| !part.trim().is_empty() && !matches!(part, "." | ".."))
}

fn rank(req: &Request) -> Result<Rankings<'_>> {
    // A common denominator keeps exact RRF ties in first-seen order.
    let scale: u64 = (1..=LIMIT).map(|rank| K + rank as u64).product();
    let mut scores = IndexMap::<&str, u64>::new();
    for (paths, weight) in [(&req.lexical, 2), (&req.hybrid, 1), (&req.structure, 1)] {
        ensure!(paths.len() <= LIMIT, "too many paths");
        for (i, path) in paths.iter().enumerate() {
            ensure!(valid_path(path), "invalid relative path");
            ensure!(!paths[..i].contains(path), "duplicate path in ranking");
            *scores.entry(path).or_default() += weight * scale / (K + i as u64 + 1);
        }
    }
    scores.sort_by(|_, a, _, b| b.cmp(a));
    let rrf: Vec<_> = scores.into_keys().take(LIMIT).collect();
    let mut anchor: Vec<_> = req.lexical.iter().take(3).map(String::as_str).collect();
    for &path in &rrf {
        if anchor.len() == LIMIT {
            break;
        }
        if !anchor.contains(&path) {
            anchor.push(path);
        }
    }
    Ok(Rankings { rrf, anchor })
}

fn main() -> Result<()> {
    let input = io::read_to_string(io::stdin().lock())?;
    // Serde also accepts positional arrays for structs.
    ensure!(input.trim_start().starts_with('{'), "expected an object");
    let req: Request = serde_json::from_str(&input)?;
    let rankings = rank(&req)?;
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, &rankings)?;
    writeln!(out)?;
    Ok(())
}
