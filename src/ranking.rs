//! Reusable in-process retrieval over caller-supplied embeddings and passages.
use super::*;

fn unit(mut v: Vec<f32>) -> Result<Vec<f32>> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    ensure!(norm.is_finite() && norm > 0., "Invalid or empty embedding");
    for x in &mut v {
        *x /= norm;
    }
    Ok(v)
}
pub struct VectorIndex {
    data: Vec<Vec<f32>>,
    dim: usize,
}
impl VectorIndex {
    pub fn new(data: Vec<Vec<f32>>) -> Result<Self> {
        let dim = data.first().context("Empty index")?.len();
        ensure!(
            data.iter().all(|v| v.len() == dim),
            "Mixed embedding dimensions"
        );
        Ok(Self {
            dim,
            data: data.into_iter().map(unit).collect::<Result<_>>()?,
        })
    }
    pub fn nearest(&self, q: &[f32], k: usize) -> Result<Vec<(usize, f32)>> {
        ensure!(self.dim == q.len(), "Query embedding dimension mismatch");
        let q = unit(q.to_vec())?;
        let mut v: Vec<_> = self
            .data
            .iter()
            .enumerate()
            .map(|(id, row)| (id, row.iter().zip(&q).map(|(a, b)| a * b).sum::<f32>()))
            .collect();
        let cmp = |a: &(usize, f32), b: &(usize, f32)| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0));
        if v.len() > k {
            v.select_nth_unstable_by(k, cmp);
            v.truncate(k);
        }
        v.sort_unstable_by(cmp);
        Ok(v)
    }
}

#[derive(Serialize, Deserialize)]
struct Posting {
    doc: usize,
    positions: Vec<usize>,
}
pub struct PassageIndex {
    lengths: Vec<usize>,
    postings: HashMap<String, Vec<Posting>>,
    mean: f64,
}
impl PassageIndex {
    pub fn new(texts: &[String]) -> Self {
        let mut postings = HashMap::<String, Vec<Posting>>::new();
        let mut lengths = Vec::with_capacity(texts.len());
        for (doc, text) in texts.iter().enumerate() {
            let words = index_tokens(text);
            lengths.push(words.len());
            for (pos, word) in words.into_iter().enumerate() {
                let rows = postings.entry(word).or_default();
                if rows.last().is_none_or(|row| row.doc != doc) {
                    rows.push(Posting {
                        doc,
                        positions: vec![],
                    });
                }
                rows.last_mut().unwrap().positions.push(pos);
            }
        }
        let mean = (lengths.iter().sum::<usize>() as f64 / texts.len().max(1) as f64).max(1.);
        Self {
            mean,
            lengths,
            postings,
        }
    }
    pub(crate) fn save(&self, db: &rusqlite::Connection) -> Result<()> {
        let mut insert = db.prepare("INSERT INTO postings VALUES (?,?)")?;
        for (word, rows) in &self.postings {
            insert.execute(rusqlite::params![word, serde_json::to_vec(rows)?])?;
        }
        db.execute(
            "INSERT INTO sizes VALUES (?)",
            [serde_json::to_vec(&self.lengths)?],
        )?;
        Ok(())
    }
    pub(crate) fn for_query(db: &rusqlite::Connection, q: &str) -> Result<Self> {
        use rusqlite::OptionalExtension;
        let lengths: Vec<usize> =
            serde_json::from_slice(
                &db.query_row("SELECT lengths FROM sizes", [], |r| r.get::<_, Vec<u8>>(0))?,
            )?;
        let mean = (lengths.iter().sum::<usize>() as f64 / lengths.len().max(1) as f64).max(1.);
        let mut postings = HashMap::new();
        let mut select = db.prepare("SELECT body FROM postings WHERE word=?")?;
        for term in tokens(q).into_iter().collect::<HashSet<_>>() {
            if let Some(bytes) = select
                .query_row([&term], |r| r.get::<_, Vec<u8>>(0))
                .optional()?
            {
                postings.insert(term, serde_json::from_slice(&bytes)?);
            }
        }
        Ok(Self {
            postings,
            lengths,
            mean,
        })
    }
    fn positions(&self, word: &str, doc: usize) -> &[usize] {
        let Some(rows) = self.postings.get(word) else {
            return &[];
        };
        rows.binary_search_by_key(&doc, |r| r.doc)
            .map(|i| rows[i].positions.as_slice())
            .unwrap_or_default()
    }
    pub fn search(&self, q: &str, nearest: &[(usize, f32)], k: usize) -> Vec<(usize, f64)> {
        let words = tokens(q);
        let mut scores = HashMap::new();
        for term in &words {
            if let Some(rows) = self.postings.get(term) {
                let idf = ((1. + self.lengths.len() as f64) / (rows.len() as f64 + 0.5)).ln();
                for row in rows {
                    let i = row.doc;
                    let n = row.positions.len() as f64;
                    *scores.entry(i).or_insert(0.) += idf * n * 2.2
                        / (n + 1.2 * (0.25 + 0.75 * self.lengths[i] as f64 / self.mean));
                }
            }
        }
        let mut rank: Vec<_> = scores.into_iter().collect();
        order(&mut rank);
        let depth = k.saturating_mul(5).max(32);
        rank.truncate(depth);
        let mut fused = HashMap::<usize, f64>::new();
        for (pos, (id, _)) in rank.into_iter().enumerate() {
            fused.insert(id, 1. / (60. + pos as f64));
        }
        for (pos, &(id, _)) in nearest.iter().take(depth).enumerate() {
            if id < self.lengths.len() {
                *fused.entry(id).or_default() += 1. / (60. + pos as f64);
            }
        }

        let terms: HashSet<_> = words.iter().collect();
        let pairs: HashSet<_> = words.windows(2).collect();
        let mut out: Vec<_> = fused
            .into_iter()
            .map(|(id, score)| {
                let found = terms
                    .iter()
                    .filter(|w| !self.positions(w, id).is_empty())
                    .count();
                let adjacent = pairs
                    .iter()
                    .filter(|pair| {
                        let first = self.positions(&pair[0], id);
                        let next = self.positions(&pair[1], id);
                        first.iter().any(|p| next.binary_search(&(p + 1)).is_ok())
                    })
                    .count();
                (
                    id,
                    score * (1. + boost(found, terms.len(), adjacent, pairs.len())),
                )
            })
            .collect();
        order(&mut out);
        out.truncate(k);
        out
    }
}
fn order(list: &mut [(usize, f64)]) {
    list.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
}
// A bounded second pass rewards coverage and adjacent query terms.
fn proximity<T: Eq + std::hash::Hash>(words: &[T], doc: &[T]) -> f64 {
    let terms: HashSet<_> = words.iter().collect();
    let pairs: HashSet<_> = words.windows(2).collect();
    let found: HashSet<_> = doc.iter().filter(|x| terms.contains(x)).collect();
    let matched: HashSet<_> = doc.windows(2).filter(|x| pairs.contains(x)).collect();
    boost(found.len(), terms.len(), matched.len(), pairs.len())
}
fn boost(found: usize, terms: usize, adjacent: usize, pairs: usize) -> f64 {
    0.3 * found as f64 / terms.max(1) as f64 + 0.45 * adjacent as f64 / pairs.max(1) as f64
}

pub fn rerank(q: &str, mut hits: Vec<QueryHit>, k: usize) -> Result<Vec<QueryHit>> {
    if hits.is_empty() {
        return Ok(hits);
    }
    if let Ok(url) = std::env::var("LLM_KG_RERANK_URL")
        && !url.is_empty()
    {
        let model = std::env::var("LLM_KG_RERANK_MODEL").context("Set LLM_KG_RERANK_MODEL")?;
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let mut req=client.post(url).json(&json!({"model":model,"query":q,"documents":hits.iter().map(|h|&h.text).collect::<Vec<_>>(),"top_n":hits.len()}));
        if let Ok(key) = std::env::var("LLM_KG_RERANK_KEY") {
            req = req.bearer_auth(key)
        }
        let body: Value = req.send()?.error_for_status()?.json()?;
        let mut seen = HashSet::new();
        for row in body["results"]
            .as_array()
            .context("Missing reranker results")?
        {
            let i = usize::try_from(row["index"].as_u64().context("Invalid reranker index")?)?;
            ensure!(
                seen.insert(i) && i < hits.len(),
                "Duplicate or unknown reranker index"
            );
            hits[i].score = row["relevance_score"]
                .as_f64()
                .context("Invalid reranker score")?;
        }
        ensure!(seen.len() == hits.len(), "Incomplete reranker response");
    } else {
        let words = tokens(q);
        for h in &mut hits {
            h.score *= 1. + proximity(&words, &index_tokens(&h.text));
        }
    }
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    hits.truncate(k);
    Ok(hits)
}
