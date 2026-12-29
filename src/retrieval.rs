use super::*;

use arc_swap::ArcSwapOption;
use index::Search;
use std::borrow::Cow;
use std::sync::{Arc, Mutex};
fn terms(text: &str) -> HashSet<String> {
    tokens(text).into_iter().collect()
}

pub(crate) fn accepted(g: &GovernanceFields) -> bool {
    matches!(g.review_state.as_str(), "approved" | "auto_accepted")
}

/// Decision context is independent of generated answers and retrieval scores.
pub fn build_context_bundle(
    question: &str,
    workspace: &Path,
    top_k: usize,
) -> Result<ContextBundle> {
    let query = terms(question);
    if query.is_empty() || top_k == 0 {
        return bundle(question, top_k, Utc::now(), std::iter::empty(), |_| {
            Ok(None)
        });
    }
    let index = Search::new(&Store(workspace.into()), false)?;
    let ranked = index.ranked(&query)?;
    let now = Utc::now();
    bundle(
        question,
        top_k,
        now,
        ranked.into_iter().map(|id| index.candidate(&id, now)),
        |id| {
            if let Some(e) = index.get::<Evidence>("evidence", id)?
                && let Some(d) = index.get::<Document>("document", &e.source_id)?
            {
                return Ok(Some((e, Cow::Owned(d))));
            }
            Ok(None)
        },
    )
}

// RPC snapshots contain records and posting lists only. Clock-dependent
// governance checks always run on the request path.
struct Snapshot {
    workspace: PathBuf,
    generation: [String; 3],
    claims: Arc<ClaimIndex>,
    docs: Arc<IndexMap<String, Document>>,
    evidence: Arc<IndexMap<String, Evidence>>,
}
struct ClaimIndex {
    slots: HashMap<String, Vec<usize>>,
    rows: Vec<Claim>,
    postings: HashMap<String, Vec<usize>>,
}
impl ClaimIndex {
    fn load(store: &Store) -> Result<Self> {
        Ok(Self::from_rows(store.load::<Claim>()?))
    }
    fn from_rows(rows: Vec<Claim>) -> Self {
        let mut slots = HashMap::<String, Vec<usize>>::new();
        let mut postings = HashMap::<String, Vec<usize>>::new();
        for (i, c) in rows.iter().enumerate() {
            if let Some(key) = timeline::slot(c) {
                slots.entry(key).or_default().push(i)
            }
            let mut keys: HashSet<_> = index_tokens(&c.text).into_iter().collect();
            for field in [&c.subject, &c.predicate, &c.object].into_iter().flatten() {
                keys.extend(index_tokens(field));
            }
            for key in keys {
                postings.entry(key).or_default().push(i);
            }
        }
        Self {
            slots,
            rows,
            postings,
        }
    }
}
#[derive(Default)]
pub(crate) struct LiveIndex {
    snapshot: ArcSwapOption<Snapshot>,
    loading: Mutex<()>,
}
impl LiveIndex {
    pub fn context(&self, question: &str, root: &Path, k: usize) -> Result<ContextBundle> {
        let _read = index::read_lock(root)?;
        let generation = index::generation(root)?;
        let current = || {
            self.snapshot
                .load_full()
                .filter(|s| s.workspace == root && s.generation == generation)
        };
        let snap = if let Some(s) = current() {
            s
        } else {
            let _load = self
                .loading
                .lock()
                .map_err(|_| anyhow::anyhow!("Index refresh failed"))?;
            if let Some(s) = current() {
                s
            } else {
                let store = Store(root.into());
                let previous = self.snapshot.load_full().filter(|s| s.workspace == root);
                let unchanged = |i: usize| {
                    previous
                        .as_ref()
                        .filter(|s| s.generation[i] == generation[i])
                };
                let claims = match unchanged(0) {
                    Some(s) => s.claims.clone(),
                    None => Arc::new(ClaimIndex::load(&store)?),
                };
                let evidence = match unchanged(1) {
                    Some(s) => s.evidence.clone(),
                    None => Arc::new(store.by_id()?),
                };
                let docs = match unchanged(2) {
                    Some(s) => s.docs.clone(),
                    None => Arc::new(store.by_id()?),
                };
                let s = Arc::new(Snapshot {
                    workspace: root.into(),
                    generation,
                    claims,
                    evidence,
                    docs,
                });
                ensure!(
                    index::generation(root)? == s.generation,
                    "Sources changed during refresh"
                );
                self.snapshot.store(Some(s.clone()));
                s
            }
        };
        from_snapshot(
            question,
            k,
            Utc::now(),
            &snap.claims,
            &snap.evidence,
            &snap.docs,
        )
    }
}
pub(crate) fn snapshot_context(
    q: &str,
    k: usize,
    t: chrono::DateTime<Utc>,
    rows: Vec<Claim>,
    ev: &IndexMap<String, Evidence>,
    docs: &IndexMap<String, Document>,
) -> Result<ContextBundle> {
    from_snapshot(q, k, t, &ClaimIndex::from_rows(rows), ev, docs)
}
fn from_snapshot(
    question: &str,
    k: usize,
    now: chrono::DateTime<Utc>,
    claims: &ClaimIndex,
    ev: &IndexMap<String, Evidence>,
    docs: &IndexMap<String, Document>,
) -> Result<ContextBundle> {
    let mut count = HashMap::<usize, usize>::new();
    for w in terms(question) {
        for &i in claims.postings.get(&w).into_iter().flatten() {
            *count.entry(i).or_default() += 1;
        }
    }
    let mut ranked: Vec<_> = count.into_iter().collect();
    ranked.sort_unstable_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| claims.rows[a.0].id.cmp(&claims.rows[b.0].id))
    });
    bundle(
        question,
        k,
        now,
        ranked.into_iter().map(|(i, _)| {
            let mut c = claims.rows[i].clone();
            if let Some(key) = timeline::slot(&c) {
                for &j in &claims.slots[&key] {
                    let d = &claims.rows[j];
                    if timeline::clash(&c, d, now) {
                        c.conflicts_with.push(d.id.clone())
                    }
                }
            }
            Ok(c)
        }),
        |id| {
            Ok(ev.get(id).and_then(|e| {
                docs.get(&e.source_id)
                    .map(|d| (e.clone(), Cow::Borrowed(d)))
            }))
        },
    )
}
fn bundle<'a>(
    question: &str,
    top_k: usize,
    valid_at: chrono::DateTime<Utc>,
    ranked: impl Iterator<Item = Result<Claim>>,
    mut pair: impl FnMut(&str) -> Result<Option<(Evidence, Cow<'a, Document>)>>,
) -> Result<ContextBundle> {
    let captured_at = Utc::now();
    let mut facts = vec![];
    let mut unknowns = vec![];
    for item in ranked {
        if facts.len() >= top_k {
            break;
        }
        let c = item?;
        let mut valid = || -> Result<Option<(Evidence, Cow<'a, Document>)>> {
            for id in &c.evidence_ids {
                if let Some((e, d)) = pair(id)?
                    && c.source_ids.contains(&e.source_id)
                    && bound(&e, &d)
                {
                    return Ok(Some((e, d)));
                }
            }
            Ok(None)
        };
        let reason = if !accepted(&c.governance) || c.status != "active" {
            "is not an accepted active fact"
        } else if !c.conflicts_with.is_empty() {
            "has unresolved conflicts"
        } else if c.valid_from.is_some_and(|t| t > valid_at)
            || c.valid_to.is_some_and(|t| t <= valid_at)
        {
            "is outside its validity window"
        } else if let Some((e, d)) = valid()? {
            let key = match (&c.subject, &c.predicate) {
                (Some(a), Some(b)) if !a.is_empty() && !b.is_empty() => format!("{a}.{b}"),
                _ => c.id.clone(),
            };
            facts.push(ContextFact {
                id: c.id,
                key,
                value: json!({
                    "text": c.text,
                    "subject": c.subject,
                    "predicate": c.predicate,
                    "object": c.object
                }),
                source_id: e.source_id.clone(),
                source_content_hash: d.hash.clone(),
                source_version: e.governance.version,
                evidence_ids: vec![e.id.clone()],
                observed_at: c.observed_at.or(e.observed_at).unwrap_or(d.ingested_at),
                valid_from: c.valid_from,
                valid_to: c.valid_to,
                conflicts_with: c.conflicts_with,
            });
            continue;
        } else {
            "has no immutable exact-quote evidence"
        };
        let message = format!("Claim {} {reason}", c.id);
        unknowns.push(message);
    }
    if facts.is_empty() {
        unknowns
            .push("No accepted fact with immutable exact-quote evidence matched the query".into())
    }
    Ok(ContextBundle {
        query: question.into(),
        captured_at,
        facts,
        unknowns,
        generated_answer: (),
        contract_version: "context-bundle/2.0".into(),
        capability_role: "context_provider".into(),
    })
}

impl QueryHit {
    pub(crate) fn hit(kind: &str, id: &str, text: &str, score: f64, ids: Vec<String>) -> Self {
        Self {
            kind: kind.into(),
            id: id.into(),
            title: None,
            path: None,
            text: text.into(),
            score,
            evidence_ids: ids,
        }
    }
    pub(crate) fn from_claim(c: &Claim) -> Self {
        Self::hit(
            "claim",
            &c.id,
            &c.text,
            c.confidence,
            c.evidence_ids.clone(),
        )
    }
    pub(crate) fn from_evidence(e: &Evidence) -> Self {
        Self::hit(
            "evidence",
            &e.id,
            &e.quote,
            e.confidence,
            vec![e.id.clone()],
        )
    }
}

fn scoped(
    store: Store,
    claims: &[String],
    evidence: &[String],
    k: usize,
) -> Result<(Vec<QueryHit>, Vec<Evidence>)> {
    let all = store.by_id::<Claim>()?;
    let data = store.by_id::<Evidence>()?;
    let mut selected = IndexMap::new();
    let mut sources = HashSet::new();
    for diverse in [true, false] {
        for c in claims.iter().filter_map(|id| all.get(id)) {
            if selected.len() >= k {
                break;
            }
            if !diverse
                || c.source_ids.is_empty()
                || c.source_ids.iter().any(|id| !sources.contains(id))
            {
                selected.insert(&c.id, c);
                sources.extend(c.source_ids.iter().cloned());
            }
        }
    }
    let mut seen = HashSet::new();
    let records: Vec<_> = selected
        .values()
        .flat_map(|c| c.evidence_ids.iter())
        .chain(evidence)
        .filter(|id| seen.insert(*id))
        .filter_map(|id| data.get(id).cloned())
        .take(k.saturating_mul(3))
        .collect();
    let hits = selected
        .values()
        .map(|c| QueryHit::from_claim(c))
        .chain(records.iter().map(QueryHit::from_evidence))
        .collect();
    Ok((hits, records))
}

fn trace(
    q: &str,
    answer: &str,
    mode: &str,
    hits: &[QueryHit],
    cmd: &Value,
) -> Result<ReasoningTrace> {
    let ids = |kind: &str| {
        hits.iter()
            .filter(|h| h.kind == kind)
            .map(|h| h.id.as_str())
            .collect::<Vec<_>>()
    };
    let claims = ids("claim");
    let relations = ids("relation");
    let evidence: BTreeSet<_> = hits
        .iter()
        .flat_map(|h| h.evidence_ids.iter().map(String::as_str))
        .chain(ids("evidence"))
        .collect();
    let step = json!({
        "id": stable_id("step",&format!("{q}:{mode}:retrieval")),
        "order": 1,
        "description": format!("Retrieved {} {mode} context hits and assembled an evidence-grounded answer draft.",hits.len()),
        "claim_ids": claims,
        "relation_ids": relations,
        "evidence_ids": evidence
    });
    let confidence = (hits.iter().take(5).map(|h| h.score).sum::<f64>()
        / hits.len().clamp(1, 5) as f64)
        .clamp(0.1, 0.95);
    let all = hits
        .iter()
        .map(|h| h.id.as_str())
        .collect::<Vec<_>>()
        .join(",");
    let input = &cmd["input"];
    Ok(from_value(json!({
        "id": stable_id("trace",&format!("{q}:{answer}:{mode}:{all}")),
        "question": q,
        "answer": answer,
        "mode": mode,
        "hits": hits,
        "used_claim_ids": claims,
        "used_relation_ids": relations,
        "used_evidence_ids": evidence,
        "reasoning_steps": [step],
        "confidence": round4(confidence),
        "decision_output": answer,
        "correlation_id": cmd["correlation_id"],
        "decision_id": cmd["decision_id"],
        "run_id": cmd["run_id"],
        "step_id": cmd["step_id"],
        "import_request_id": input["import_request_id"],
        "input_claim_ids": strings(&input["claim_ids"]),
        "input_evidence_ids": strings(&input["evidence_ids"]),
        "evidence_snapshot_hash": input["evidence_snapshot_hash"]
    }))?)
}

impl Settings {
    pub fn query_knowledge(
        &self,
        q: &str,
        k: usize,
        mode: &str,
        persist: bool,
    ) -> Result<QueryResult> {
        self.query_runtime(q, k, mode, persist, &Value::Null)
    }

    pub fn query_runtime(
        &self,
        q: &str,
        k: usize,
        mode: &str,
        persist: bool,
        cmd: &Value,
    ) -> Result<QueryResult> {
        ensure!(
            matches!(mode, "basic" | "local"),
            "mode must be one of: basic, local"
        );
        for key in ["claim_ids", "evidence_ids"] {
            if let Some(ids) = cmd["input"].get(key) {
                ensure!(
                    ids.as_array()
                        .is_some_and(|a| a.iter().all(Value::is_string)),
                    "Invalid runtime scope: {key}"
                );
            }
        }
        let claims = strings(&cmd["input"]["claim_ids"]);
        let ids = strings(&cmd["input"]["evidence_ids"]);
        let limited = !claims.is_empty() || !ids.is_empty();
        let (hits, evidence) = if limited {
            scoped(self.store(), &claims, &ids, k)?
        } else if k == 0 || tokens(q).is_empty() {
            (vec![], vec![])
        } else if let Some(db) = self.database() {
            db.search_model(
                q,
                &self.embed_texts(&[q])?[0],
                k,
                mode,
                Some(&self.embedding_model),
            )?
        } else {
            index::local(self.store(), q, k, mode)?
        };
        let mut result = QueryResult {
            question: q.into(),
            mode: mode.into(),
            answer: String::new(),
            hits,
            evidence,
            trace_id: None,
        };
        if limited && result.hits.is_empty() {
            result.answer = "No records from the requested import scope were found.".into();
            return Ok(result);
        }
        let context = result
            .hits
            .iter()
            .map(|h| {
                let title = if limited {
                    String::new()
                } else {
                    format!("{}\n", h.title.as_deref().unwrap_or(""))
                };
                format!(
                    "[{}:{}] {title}{}\nEvidence: {}",
                    h.kind,
                    h.id,
                    h.text,
                    h.evidence_ids.join(", ")
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        result.answer = self.llm()?.answer_question(q, &context, mode)?;
        if persist {
            let t = trace(q, &result.answer, mode, &result.hits, cmd)?;
            self.save(&t)?;
            result.trace_id = Some(t.id)
        }
        Ok(result)
    }

    pub fn trace_query(&self, id: &str) -> Result<ReasoningTrace> {
        self.get(id)?
            .with_context(|| format!("Reasoning trace not found: {id}"))
    }

    pub fn list_reasoning_traces(&self) -> Result<Vec<ReasoningTrace>> {
        self.store().load()
    }

    pub fn export_reasoning_trace(&self, id: &str) -> Result<Value> {
        let trace = self.trace_query(id)?;
        let steps = trace
            .reasoning_steps
            .iter()
            .map(|s| {
                json!({
                    "id": s.id,
                    "order": s.order,
                    "description": s.description,
                    "claim_ids": s.claim_ids,
                    "evidence_ids": s.evidence_ids
                })
            })
            .collect::<Vec<_>>();
        Ok(json!({
            "id": id,
            "question": trace.question,
            "final_answer": trace.answer,
            "reasoning_steps": steps,
            "used_claim_ids": trace.used_claim_ids,
            "used_relation_ids": trace.used_relation_ids,
            "used_evidence_ids": trace.used_evidence_ids,
            "confidence": trace.confidence,
            "reusable": false
        }))
    }
}

pub(crate) fn active(c: &Claim, now: chrono::DateTime<Utc>) -> bool {
    accepted(&c.governance)
        && c.status == "active"
        && c.conflicts_with.is_empty()
        && c.valid_from.is_none_or(|v| v <= now)
        && c.valid_to.is_none_or(|v| v > now)
}
pub(crate) fn bound(e: &Evidence, d: &Document) -> bool {
    accepted(&e.governance)
        && e.governance.version > 0
        && !d.hash.is_empty()
        && e.source_content_hash.as_ref() == Some(&d.hash)
        && !e.quote.trim().is_empty()
        && e.matches_span(d)
}
pub(crate) fn depth(q: &str) -> usize {
    let lower = q.to_lowercase();
    if [
        "multi-hop",
        "indirect",
        "chain",
        "间接",
        "路径",
        "多跳",
        "链路",
    ]
    .iter()
    .any(|s| lower.contains(s))
    {
        3
    } else if [
        "connect",
        "relationship",
        "depend",
        "related",
        "through",
        "关联",
        "关系",
        "依赖",
        "通过",
    ]
    .iter()
    .any(|s| lower.contains(s))
    {
        2
    } else {
        1
    }
}
pub(crate) fn fuse(lists: Vec<Vec<QueryHit>>, limit: usize) -> Vec<QueryHit> {
    let mut map = IndexMap::new();
    for list in lists {
        let mut seen = HashSet::new();
        for (i, mut h) in list.into_iter().enumerate() {
            let key = (h.kind.clone(), h.id.clone());
            if !seen.insert(key.clone()) {
                continue;
            }
            h.score = 0.;
            map.entry(key).or_insert(h).score += 1. / (61. + i as f64);
        }
    }
    let mut hits: Vec<_> = map.into_values().collect();
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    hits.truncate(limit);
    hits
}
