//! Development-only file localization over caller-supplied Git paths.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, Write};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    question: String,
    files: Vec<String>,
    limit: usize,
}

#[derive(Serialize)]
struct Rankings<'a> {
    lexical: Vec<&'a str>,
    structure: Vec<&'a str>,
    hybrid: Vec<&'a str>,
}

// Normalize HTTPServer, http_server and http-server to the same parts.
fn words(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    for word in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        let mut start = 0;
        let mut previous = ' ';
        let mut chars = word.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if i > 0
                && c.is_uppercase()
                && (!previous.is_uppercase() || chars.peek().is_some_and(|(_, n)| n.is_lowercase()))
            {
                parts.push(word[start..i].to_lowercase());
                start = i;
            }
            previous = c;
        }
        parts.push(word[start..].to_lowercase());
    }
    parts
}

fn mentioned(question: &str, path: &str) -> bool {
    let joins = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-');
    question.match_indices(path).any(|(start, _)| {
        let rest = &question[start + path.len()..];
        !question[..start].ends_with(joins)
            && !rest.starts_with(joins)
            && !rest.starts_with('/')
            && !rest.strip_prefix('.').is_some_and(|s| s.starts_with(joins))
    })
}

// Prefer the longest complete trailing path, even in a stack trace with a line number.
fn reference(question: &str, folded: &str, path: &str) -> usize {
    let name = path.rsplit('/').next().unwrap();
    if name.is_empty() || !mentioned(folded, &name.to_lowercase()) {
        return 0;
    }
    let mut score = 0;
    for (depth, (offset, _)) in path.rmatch_indices('/').enumerate() {
        let suffix = &path[offset + 1..];
        if !mentioned(folded, &suffix.to_lowercase()) {
            return score;
        }
        score = 3 * depth + 1 + usize::from(mentioned(question, suffix));
    }
    if mentioned(folded, &path.to_lowercase()) {
        score = 3 * path.matches('/').count() + 2 + usize::from(mentioned(question, path));
    }
    score
}

fn rank(req: &Request) -> Result<Rankings<'_>> {
    ensure!(!req.question.trim().is_empty(), "blank question");
    let mut seen = HashSet::new();
    let mut paths = Vec::new();
    for path in &req.files {
        ensure!(!path.is_empty() && !path.contains('\0'), "invalid Git path");
        if seen.insert(path.as_str()) {
            paths.push(path.as_str());
        }
    }
    let count = req.limit.min(paths.len());
    if count == 0 {
        return Ok(Rankings {
            lexical: vec![],
            structure: vec![],
            hybrid: vec![],
        });
    }

    let folded = req.question.to_lowercase();
    let identifiers: HashSet<_> = req
        .question
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .filter(|s| !s.is_empty())
        .map(|s| words(s).concat())
        .collect();
    let mut terms = HashMap::new();
    for word in words(&req.question) {
        let id = terms.len();
        terms.entry(word).or_insert(id);
    }
    let mut frequency = vec![0; terms.len()];
    let mut matches = Vec::with_capacity(paths.len());
    let mut lengths = Vec::with_capacity(paths.len());
    let mut structure = Vec::with_capacity(paths.len());
    let mut references = Vec::with_capacity(paths.len());
    for path in &paths {
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
        let mut parts = words(stem);
        let mut signal = 6 * usize::from(identifiers.contains(&parts.concat()));
        let stem_len = parts.len();
        parts.extend(words(dir));
        let base_len = parts.len();
        parts.extend(words(ext));
        lengths.push(parts.len());
        let mut hits = Vec::new();
        for (pos, word) in parts.iter().enumerate() {
            if let Some(&id) = terms.get(word) {
                if !hits.contains(&id) {
                    frequency[id] += 1;
                    signal += if pos < stem_len {
                        4
                    } else if pos < base_len {
                        2
                    } else {
                        1
                    };
                }
                hits.push(id);
            }
        }
        hits.sort_unstable();
        matches.push(hits);
        structure.push(signal as f64);
        references.push(reference(&req.question, &folded, path));
    }

    // Same BM25 weights as KG's PassageIndex, retaining only query-term hits
    // and raw scores (before reciprocal-rank fusion).
    let n = paths.len() as f64;
    let mean = (lengths.iter().sum::<usize>() as f64 / n).max(1.0);
    let idf: Vec<_> = frequency
        .iter()
        .map(|&df| ((n + 1.) / (df as f64 + 0.5)).ln())
        .collect();
    let lexical: Vec<f64> = matches
        .iter()
        .zip(lengths)
        .map(|(hits, len)| {
            let norm = 1.2 * (0.25 + 0.75 * len as f64 / mean);
            hits.chunk_by(|a, b| a == b)
                .map(|group| {
                    let tf = group.len() as f64;
                    idf[group[0]] * tf * 2.2 / (tf + norm)
                })
                .sum()
        })
        .collect();
    let scale = |v: &[f64]| v.iter().copied().fold(f64::EPSILON, f64::max);
    let (l, s) = (scale(&lexical), scale(&structure));
    let hybrid: Vec<_> = (0..paths.len())
        .map(|i| 3.0 * references[i] as f64 + lexical[i] / l + structure[i] / s)
        .collect();

    let top = |scores: &[f64]| {
        let mut order: Vec<_> = (0..paths.len()).collect();
        let cmp = |&a: &usize, &b: &usize| scores[b].total_cmp(&scores[a]).then(a.cmp(&b));
        if count < order.len() {
            order.select_nth_unstable_by(count, cmp);
            order.truncate(count);
        }
        order.sort_unstable_by(cmp);
        order.into_iter().map(|i| paths[i]).collect()
    };
    Ok(Rankings {
        lexical: top(&lexical),
        structure: top(&structure),
        hybrid: top(&hybrid),
    })
}

fn main() -> Result<()> {
    let mut out = io::stdout().lock();
    for (i, line) in io::stdin().lock().lines().enumerate() {
        let process = || -> Result<()> {
            let line = line?;
            ensure!(
                line.trim_start().starts_with('{'),
                "expected a request object"
            );
            let req: Request = serde_json::from_str(&line)?;
            serde_json::to_writer(&mut out, &rank(&req)?)?;
            writeln!(out)?;
            out.flush()?;
            Ok(())
        };
        process().with_context(|| format!("line {}", i + 1))?;
    }
    Ok(())
}
