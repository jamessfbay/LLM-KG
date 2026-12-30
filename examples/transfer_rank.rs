//! Development-only, label-free reranking for FinQA and repository passages.
use anyhow::{Context, Result, ensure};
use llm_kg::PassageIndex;
use serde::{Deserialize, Serialize, de::IgnoredAny};
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, Write};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    question: String,
    passages: Vec<Passage>,
    prefix: Vec<String>,
    limit: usize,
}

#[derive(Deserialize)]
struct Passage {
    id: String,
    text: String,
    // Flatten also requires a map, ruling out positional [id, text] input.
    #[serde(flatten)]
    extra: HashMap<String, IgnoredAny>,
}

#[derive(Serialize)]
struct Rankings<'a> {
    lexical: Vec<&'a str>,
    structure: Vec<&'a str>,
    hybrid: Vec<&'a str>,
    coverage: Vec<&'a str>,
}

// Keep both the parts and a common spelling for HTTPServer and http_server.
fn keywords(text: &str) -> Vec<String> {
    const STOP: &[&str] = &[
        "a", "an", "the", "in", "on", "of", "to", "and", "or", "for", "is", "are", "was", "were",
        "what", "how", "did", "from", "by",
    ];
    let mut words = Vec::new();
    for token in text.split(|c: char| !c.is_alphanumeric() && c != '_') {
        let mut parts = Vec::new();
        for word in token.split('_').filter(|s| !s.is_empty()) {
            let mut start = 0;
            let mut previous = ' ';
            let mut chars = word.char_indices().peekable();
            while let Some((i, c)) = chars.next() {
                if i > 0
                    && c.is_uppercase()
                    && (!previous.is_uppercase()
                        || chars.peek().is_some_and(|(_, next)| next.is_lowercase()))
                {
                    parts.push(word[start..i].to_lowercase());
                    start = i;
                }
                previous = c;
            }
            parts.push(word[start..].to_lowercase());
        }
        if parts.len() > 1 {
            parts.push(parts.join("_"));
        }
        words.extend(parts.into_iter().filter(|s| !STOP.contains(&s.as_str())));
    }
    words
}

type Terms = HashSet<String>;

fn structure(text: &str, terms: &Terms, query: &Terms) -> usize {
    let mut score = 0;
    for term in terms.intersection(query) {
        score += if term.contains('_') {
            5
        } else if term.bytes().any(|c| c.is_ascii_digit()) {
            3
        } else {
            1
        };
    }
    let value = terms
        .iter()
        .any(|s| s.parse::<u64>().is_ok_and(|n| !(1900..=2099).contains(&n)));
    let table = text.contains(['|', '\t', '%', '$']);
    // A number-bearing row is useful even when its column year is elsewhere.
    (score * 3) + 2 * usize::from(value) + usize::from(table)
}

fn rank(req: &Request) -> Result<Rankings<'_>> {
    ensure!(!req.question.trim().is_empty(), "blank question");
    ensure!(req.prefix.len() <= req.limit, "prefix exceeds limit");
    let mut ids = HashMap::new();
    for (i, p) in req.passages.iter().enumerate() {
        ensure!(p.extra.is_empty(), "unknown passage field");
        ensure!(
            !p.id.trim().is_empty() && ids.insert(&p.id, i).is_none(),
            "blank or duplicate ID"
        );
    }
    let mut prefix = Vec::new();
    for id in &req.prefix {
        prefix.push(ids.remove(id).context("unknown or repeated prefix ID")?);
    }
    let pool: Vec<_> = (0..req.passages.len())
        .filter(|&i| ids.contains_key(&req.passages[i].id))
        .collect();
    let count = pool.len().min(req.limit - prefix.len());
    let query = keywords(&req.question);
    let mut texts = Vec::new();
    let mut terms = Vec::new();
    for passage in &req.passages {
        let words = keywords(&passage.text);
        texts.push(words.join(" "));
        terms.push(words.into_iter().collect::<Terms>());
    }
    let mut lexical = vec![0.0; texts.len()];
    for (i, score) in PassageIndex::new(&texts).search(&query.join(" "), &[], texts.len()) {
        lexical[i] = score;
    }
    let query: Terms = query.into_iter().collect();
    let signals: Vec<_> = req
        .passages
        .iter()
        .zip(&terms)
        .map(|(p, t)| structure(&p.text, t, &query) as f64)
        .collect();
    let scale = |scores: &[f64]| scores.iter().copied().fold(0.0, f64::max).max(f64::EPSILON);
    let (l, s) = (scale(&lexical), scale(&signals));
    let hybrid: Vec<_> = lexical
        .iter()
        .zip(&signals)
        .map(|(a, b)| a / l + b / s)
        .collect();

    let result = |tail: &[usize]| {
        prefix
            .iter()
            .chain(tail)
            .map(|&i| req.passages[i].id.as_str())
            .collect::<Vec<_>>()
    };
    let ordered = |scores: &[f64]| {
        let mut order = pool.clone();
        order.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]));
        order
    };
    let lexical = result(&ordered(&lexical)[..count]);
    let structure = result(&ordered(&signals)[..count]);
    let mut remaining = ordered(&hybrid);
    let hybrid = result(&remaining[..count]);

    // Greedily cover remaining query terms, then prefer fresh context among relevant hits.
    let mut covered: HashSet<&String> = prefix.iter().flat_map(|&i| &terms[i]).collect();
    let mut tail = Vec::new();
    for _ in 0..count {
        let key = |i: usize| {
            let gain = terms[i]
                .intersection(&query)
                .filter(|t| !covered.contains(*t))
                .count();
            let fresh =
                !terms[i].is_disjoint(&query) && terms[i].iter().any(|t| !covered.contains(t));
            std::cmp::Reverse((gain, fresh))
        };
        // min_by_key takes the first tie, preserving hybrid then input order.
        let pos = (0..remaining.len())
            .min_by_key(|&j| key(remaining[j]))
            .unwrap();
        let i = remaining.remove(pos);
        covered.extend(&terms[i]);
        tail.push(i);
    }
    Ok(Rankings {
        lexical,
        structure,
        hybrid,
        coverage: result(&tail),
    })
}

fn process(line: &str, output: &mut impl Write) -> Result<()> {
    ensure!(
        line.trim_start().starts_with('{'),
        "expected a request object"
    );
    let req: Request = serde_json::from_str(line)?;
    serde_json::to_writer(&mut *output, &rank(&req)?)?;
    writeln!(output)?;
    output.flush()?;
    Ok(())
}

fn main() -> Result<()> {
    let mut out = io::stdout().lock();
    for (i, line) in io::stdin().lock().lines().enumerate() {
        process(&line?, &mut out).with_context(|| format!("line {}", i + 1))?;
    }
    Ok(())
}
