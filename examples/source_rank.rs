//! Resident, metadata-only Go source ranking. Invalid requests produce empty rankings.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, BufRead, Write};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    path: String,
    package: String,
    symbols: Vec<String>,
    calls: Vec<String>,
    imports: Vec<String>,
    terms: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    question: String,
    docs: Vec<Document>,
}

#[derive(Default, Serialize)]
struct Rankings {
    semantic: Vec<String>,
    graph: Vec<String>,
}

fn words(text: &str) -> Vec<String> {
    let mut result = Vec::new();
    for part in text.split(|c: char| !c.is_alphanumeric()).filter(|s| !s.is_empty()) {
        let chars: Vec<_> = part.char_indices().collect();
        let mut start = 0;
        for i in 1..chars.len() {
            let (offset, c) = chars[i];
            if c.is_uppercase()
                && (chars[i - 1].1.is_lowercase()
                    || chars[i - 1].1.is_numeric()
                    || (chars[i - 1].1.is_uppercase()
                        && chars.get(i + 1).is_some_and(|(_, next)| next.is_lowercase())))
            {
                result.push(part[start..offset].to_lowercase());
                start = offset;
            }
        }
        result.push(part[start..].to_lowercase());
    }
    result
}

fn identifier(value: &str) -> bool {
    let mut chars = value.chars();
    chars.next().is_some_and(|c| c == '_' || c.is_alphabetic())
        && chars.all(|c| c == '_' || c.is_alphanumeric())
}

fn valid(doc: &Document) -> bool {
    doc.path.ends_with(".go")
        && !doc.path.starts_with('/')
        && !doc.path.contains(['\\', '\0'])
        && doc.path.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
        && identifier(&doc.package)
        && doc.symbols.iter().all(|s| identifier(s))
        && doc.calls.iter().all(|s| {
            let parts: Vec<_> = s.split('.').collect();
            (1..=2).contains(&parts.len()) && parts.iter().all(|p| identifier(p))
        })
        && doc.imports.iter().chain(&doc.terms).all(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
}

fn penalty(path: &str) -> f64 {
    let vendor = path.split('/').any(|p| p == "vendor");
    let test = path.ends_with("_test.go") || path.split('/').any(|p| p == "testdata");
    (if vendor { 0.25 } else { 1.0 }) * if test { 0.5 } else { 1.0 }
}

fn rank(req: Request) -> Rankings {
    if req.question.trim().is_empty() || req.question.contains('\0') || !req.docs.iter().all(valid) {
        return Rankings::default();
    }
    // First occurrence wins for repeated paths; ties preserve input order.
    let mut seen = BTreeSet::new();
    let docs: Vec<_> = req.docs.iter().filter(|d| seen.insert(&d.path)).collect();
    let n = docs.len();
    if n == 0 { return Rankings::default(); }
    let query: BTreeSet<_> = words(&req.question).into_iter().collect();
    let exact: BTreeSet<_> = req.question.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|s| !s.is_empty()).map(str::to_lowercase).collect();
    let mut frequencies = BTreeMap::<String, usize>::new();
    let mut bags = Vec::new();
    let mut declarations = BTreeMap::<String, Vec<usize>>::new();
    let mut packages = BTreeMap::<String, Vec<usize>>::new();
    for (i, doc) in docs.iter().enumerate() {
        let mut bag = BTreeMap::<String, f64>::new();
        for (text, weight) in std::iter::once((&doc.path, 3.0))
            .chain(std::iter::once((&doc.package, 3.0)))
            .chain(doc.symbols.iter().map(|s| (s, 5.0)))
            .chain(doc.calls.iter().map(|s| (s, 1.5)))
            .chain(doc.imports.iter().map(|s| (s, 1.0)))
            .chain(doc.terms.iter().map(|s| (s, 1.0)))
        {
            for word in words(text) { *bag.entry(word).or_default() += weight; }
        }
        for word in bag.keys() { *frequencies.entry(word.clone()).or_default() += 1; }
        bags.push(bag);
        packages.entry(doc.package.clone()).or_default().push(i);
        let dir = doc.path.rsplit_once('/').map_or("", |(dir, _)| dir);
        if !dir.is_empty() && dir != doc.package {
            packages.entry(dir.to_string()).or_default().push(i);
        }
        for symbol in &doc.symbols {
            declarations.entry(symbol.clone()).or_default().push(i);
            declarations.entry(format!("{}.{}", doc.package, symbol)).or_default().push(i);
        }
    }
    let idf = |df: usize| (1.0 + (n as f64 - df as f64 + 0.5) / (df as f64 + 0.5)).ln();
    let mean = (bags.iter().map(|b| b.values().sum::<f64>()).sum::<f64>() / n as f64).max(1.0);
    let semantic: Vec<_> = docs.iter().zip(&bags).map(|(doc, bag)| {
        let norm = 1.2 * (0.25 + 0.75 * bag.values().sum::<f64>() / mean);
        let mut score: f64 = query.iter().filter_map(|q| bag.get(q).map(|tf| {
            idf(frequencies[q]) * tf * 2.2 / (tf + norm)
        })).sum();
        for symbol in doc.symbols.iter().collect::<BTreeSet<_>>() {
            if exact.contains(&symbol.to_lowercase()) {
                let df = declarations[symbol].iter().copied().collect::<BTreeSet<_>>().len();
                score += 9.0 * idf(df);
            }
        }
        if exact.contains(&doc.package.to_lowercase()) { score += 3.0 * idf(packages[&doc.package].len()); }
        let path_words: BTreeSet<_> = words(&doc.path).into_iter().collect();
        score += path_words.intersection(&query).map(|w| 2.0 * idf(frequencies[w])).sum::<f64>();
        score * penalty(&doc.path)
    }).collect();
    // Directed caller/importer -> declarations/packages; normalize both ambiguity
    // and outgoing degree so generic calls and large packages cannot dominate.
    let mut edges = vec![BTreeMap::<usize, f64>::new(); n];
    for (i, doc) in docs.iter().enumerate() {
        for (name, index, strength) in doc.calls.iter().map(|s| (s, &declarations, 1.0))
            .chain(doc.imports.iter().map(|s| (s, &packages, 0.4)))
        {
            let matches = index.get(name).or_else(|| {
                if strength < 1.0 { index.get(name.rsplit('/').next().unwrap_or(name)) } else { None }
            });
            if let Some(matches) = matches {
                let targets: BTreeSet<_> = matches.iter().copied().filter(|j| *j != i).collect();
                let weight = strength / (targets.len().max(1) as f64).powf(1.5);
                for j in targets { edges[i].entry(j).and_modify(|w| *w = w.max(weight)).or_insert(weight); }
            }
        }
    }
    let mut graph = semantic.clone();
    for _ in 0..2 {
        let mut next = semantic.clone();
        for (i, neighbors) in edges.iter().enumerate() {
            let degree = neighbors.values().sum::<f64>().max(1.0);
            for (&j, &weight) in neighbors {
                next[j] += 0.4 * graph[i] * weight / degree * penalty(&docs[j].path);
            }
        }
        graph = next;
    }
    let top = |scores: &[f64]| {
        let mut order: Vec<_> = (0..n).collect();
        order.sort_by(|&a, &b| scores[b].total_cmp(&scores[a])
            .then_with(|| penalty(&docs[b].path).total_cmp(&penalty(&docs[a].path)))
            .then(a.cmp(&b)));
        order.into_iter().take(5).map(|i| docs[i].path.clone()).collect()
    };
    Rankings { semantic: top(&semantic), graph: top(&graph) }
}

fn main() -> io::Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::BufWriter::new(io::stdout().lock());
    for line in stdin.lock().lines() {
        let line = line?;
        let result = serde_json::from_str::<Request>(&line).map(rank).unwrap_or_default();
        serde_json::to_writer(&mut stdout, &result)?;
        writeln!(stdout)?;
        stdout.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn camel_and_acronyms() {
        assert_eq!(words("HTTPServer readJSON snake_case"), ["http", "server", "read", "json", "snake", "case"]);
    }
    #[test]
    fn graph_promotes_called_declaration() {
        let req = serde_json::from_value(serde_json::json!({"question":"LaunchRocket", "docs":[
            {"path":"launch.go","package":"p","symbols":["LaunchRocket"],"calls":["p.Ignite"],"imports":[],"terms":[]},
            {"path":"other.go","package":"p","symbols":["Other"],"calls":[],"imports":[],"terms":[]},
            {"path":"ignite.go","package":"p","symbols":["Ignite"],"calls":[],"imports":[],"terms":[]}
        ]})).unwrap();
        let result = rank(req);
        assert_eq!(result.semantic, ["launch.go", "other.go", "ignite.go"]);
        assert_eq!(result.graph, ["launch.go", "ignite.go", "other.go"]);
    }
}
