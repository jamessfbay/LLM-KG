//! Extractive communities over accepted, evidence-bound claims.
use super::*;

#[derive(Serialize, Deserialize)]
pub struct Link {
    pub source: String,
    pub target: String,
    pub predicate: String,
    pub claim: String,
    pub text: String,
    pub evidence: Vec<String>,
}
#[derive(Serialize, Deserialize)]
pub struct Community {
    pub label: String,
    pub summary: String,
    pub links: Vec<Link>,
}

fn partition(links: Vec<Link>) -> Vec<Community> {
    let mut neighbors = BTreeMap::<&str, Vec<&str>>::new();
    for e in &links {
        neighbors.entry(&e.source).or_default().push(&e.target);
        neighbors.entry(&e.target).or_default().push(&e.source);
    }
    // Asynchronous label propagation with stable tie-breaking.
    let mut labels: BTreeMap<_, _> = neighbors.keys().map(|&n| (n, n)).collect();
    for _ in 0..20 {
        let mut changed = false;
        for (&node, peers) in &neighbors {
            let mut votes = BTreeMap::new();
            for peer in peers {
                *votes.entry(labels[peer]).or_insert(0usize) += 1;
            }
            let best = votes
                .into_iter()
                .max_by_key(|(name, n)| (*n, std::cmp::Reverse(*name)))
                .unwrap()
                .0;
            changed |= labels.insert(node, best) != Some(best);
        }
        if !changed {
            break;
        }
    }
    let groups: Vec<_> = links
        .iter()
        .map(|e| labels[e.source.as_str()].to_owned())
        .collect();
    let mut grouped = BTreeMap::<String, Vec<Link>>::new();
    for (key, link) in groups.into_iter().zip(links) {
        grouped.entry(key).or_default().push(link);
    }
    let mut out: Vec<_> = grouped
        .into_iter()
        .map(|(label, links)| {
            let summary = links
                .iter()
                .take(3)
                .map(|e| truncate(&e.text, 180))
                .collect::<Vec<_>>()
                .join(" ");
            Community {
                label,
                summary,
                links,
            }
        })
        .collect();
    out.sort_by_key(|g| std::cmp::Reverse(g.links.len()));
    out
}

impl Store {
    pub fn communities(&self) -> Result<Vec<Community>> {
        let _lock = index::read_lock(&self.0)?;
        Ok(self.build_communities(Utc::now())?.0)
    }
    fn build_communities(
        &self,
        now: chrono::DateTime<Utc>,
    ) -> Result<(Vec<Community>, Option<chrono::DateTime<Utc>>)> {
        let docs = self.by_id::<Document>()?;
        let evidence = self.by_id::<Evidence>()?;
        let claims = self.load::<Claim>()?;
        let expires = claims
            .iter()
            .flat_map(|c| [c.valid_from, c.valid_to])
            .flatten()
            .filter(|t| *t > now)
            .min();
        let mut values = HashMap::<String, HashSet<String>>::new();
        for c in &claims {
            if retrieval::active(c, now)
                && let Some(slot) = timeline::slot(c)
            {
                values
                    .entry(slot)
                    .or_default()
                    .insert(normalize(c.object.as_deref().unwrap()).to_lowercase());
            }
        }
        let mut links = vec![];
        for c in claims {
            if !retrieval::active(&c, now)
                || timeline::slot(&c).is_some_and(|key| values[&key].len() > 1)
            {
                continue;
            }
            let valid: Vec<_> = c
                .evidence_ids
                .iter()
                .filter_map(|id| evidence.get(id))
                .filter(|e| {
                    c.source_ids.contains(&e.source_id)
                        && docs
                            .get(&e.source_id)
                            .is_some_and(|d| retrieval::bound(e, d))
                })
                .collect();
            let Some(first) = valid.first() else { continue };
            let doc = &docs[&first.source_id];
            let (source, predicate, target) = match (c.subject, c.predicate, c.object) {
                (Some(s), Some(p), Some(o)) if !s.is_empty() && !o.is_empty() => (s, p, o),
                _ => (
                    format!("{} [{}]", doc.title, doc.id),
                    "supports".into(),
                    c.id.clone(),
                ),
            };
            links.push(Link {
                source,
                predicate,
                target,
                claim: c.id,
                text: c.text,
                evidence: valid.into_iter().map(|e| e.id.clone()).collect(),
            });
        }
        Ok((partition(links), expires))
    }
    pub fn export_graph(&self, path: &Path) -> Result<()> {
        let data = serde_json::to_string(&self.communities()?)?.replace('<', "\\u003c");
        let html = include_str!("graph.html").replacen("__DATA__", &data, 1);
        use std::io::Write;
        fs::File::create_new(path)?.write_all(html.as_bytes())?;
        Ok(())
    }

    fn global(&self, q: &str, k: usize) -> Result<Vec<QueryHit>> {
        use rusqlite::{OptionalExtension, params};
        let _lock = index::read_lock(&self.0)?;
        let mut db = ledger::open(&self.0.join(".llm_kg/communities-v1.sqlite3"))?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS stamp(generation TEXT PRIMARY KEY,since TEXT,expires TEXT);
        CREATE TABLE IF NOT EXISTS groups_cache(id INTEGER PRIMARY KEY,body BLOB);
        CREATE TABLE IF NOT EXISTS postings(word TEXT PRIMARY KEY,body BLOB) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS sizes(lengths BLOB);",
        )?;
        let generation = serde_json::to_string(&index::generation(&self.0)?)?;
        let now = Utc::now();
        let stamp: Option<(String, Option<String>)> = tx
            .query_row(
                "SELECT since,expires FROM stamp WHERE generation=?",
                [&generation],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let fresh = match stamp {
            Some((since, expires)) => {
                since.parse::<chrono::DateTime<Utc>>()? <= now
                    && expires
                        .map(|t| t.parse::<chrono::DateTime<Utc>>())
                        .transpose()?
                        .is_none_or(|end| now < end)
            }
            None => false,
        };
        if !fresh {
            let (groups, expires) = self.build_communities(now)?;
            tx.execute_batch("DELETE FROM stamp;DELETE FROM groups_cache;DELETE FROM postings;DELETE FROM sizes;")?;
            let mut texts = vec![];
            let mut save = tx.prepare("INSERT INTO groups_cache VALUES (?,?)")?;
            for (id, g) in groups.iter().enumerate() {
                save.execute(params![id as i64, serde_json::to_vec(g)?])?;
                texts.push(
                    g.links
                        .iter()
                        .map(|l| format!("{} {} {} {}", l.source, l.predicate, l.target, l.text))
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            }
            PassageIndex::new(&texts).save(&tx)?;
            tx.execute(
                "INSERT INTO stamp VALUES (?,?,?)",
                params![
                    generation,
                    now.to_rfc3339(),
                    expires.map(|t| t.to_rfc3339())
                ],
            )?;
        }
        let mut ranked = PassageIndex::for_query(&tx, q)?.search(q, &[], k);
        if ranked.is_empty() && overview(q) {
            let n = tx.query_row("SELECT count(*) FROM groups_cache", [], |r| {
                r.get::<_, i64>(0)
            })? as usize;
            ranked.extend((0..n.min(k)).map(|i| (i, 1. / (1. + i as f64))));
        }
        let mut groups = HashMap::<usize, Community>::new();
        for &(id, _) in &ranked {
            let bytes: Vec<u8> = tx.query_row(
                "SELECT body FROM groups_cache WHERE id=?",
                [id as i64],
                |r| r.get(0),
            )?;
            groups.insert(id, serde_json::from_slice(&bytes)?);
        }
        tx.commit()?;
        // Within each matching community prefer links that contain the query.
        let words: HashSet<_> = tokens(q).into_iter().collect();
        for &(i, _) in &ranked {
            groups.get_mut(&i).unwrap().links.sort_by_cached_key(|l| {
                let text = format!("{} {} {} {}", l.source, l.predicate, l.target, l.text);
                let terms: HashSet<_> = tokens(&text).into_iter().collect();
                std::cmp::Reverse(terms.intersection(&words).count())
            });
        }
        // Interleave communities to retain breadth for overview questions.
        let mut hits = vec![];
        for pos in 0..k {
            let before = hits.len();
            for &(i, score) in &ranked {
                let g = &groups[&i];
                if let Some(link) = g.links.get(pos) {
                    let mut hit = QueryHit::hit(
                        "claim",
                        &link.claim,
                        &link.text,
                        score / (1. + pos as f64),
                        link.evidence.clone(),
                    );
                    hit.title = Some(g.label.clone());
                    hits.push(hit);
                    if hits.len() == k {
                        return Ok(hits);
                    }
                }
            }
            if hits.len() == before {
                break;
            }
        }
        Ok(hits)
    }
}
fn overview(q: &str) -> bool {
    let text = q.to_lowercase();
    [
        "overall", "overview", "summari", "themes", "trends", "全局", "总体", "概览", "总结",
        "趋势",
    ]
    .iter()
    .any(|w| text.contains(w))
}
impl Settings {
    /// Exploratory search. Only context bundles carry decision-grade filtering.
    pub fn search(&self, q: &str, mode: &str, k: usize) -> Result<Vec<QueryHit>> {
        ensure!(
            (1..=100).contains(&k) && !tokens(q).is_empty(),
            "Expected a question and 1–100 results"
        );
        let mode = match mode {
            "auto" if overview(q) => "global",
            "auto" if retrieval::depth(q) > 1 => "hybrid",
            "auto" => "basic",
            "local" | "basic" | "hybrid" | "global" => mode,
            _ => bail!("Unknown search mode"),
        };
        let depth = k * 4;
        let mut lists = vec![];
        if mode != "global" {
            let local = if mode == "hybrid" { "local" } else { mode };
            let (hits, _) = index::local(self.store(), q, depth, local)?;
            lists.push(hits);
        }
        if matches!(mode, "hybrid" | "global") {
            lists.push(self.store().global(q, depth)?);
        }
        ranking::rerank(q, retrieval::fuse(lists, depth), k)
    }
}
