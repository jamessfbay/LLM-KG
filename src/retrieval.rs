use super::*;

fn terms(text: &str) -> HashSet<String> {
    static TERM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[a-z0-9]{3,}|[\u{3400}-\u{9fff}]+").unwrap());
    let mut terms = HashSet::new();
    for m in TERM.find_iter(&text.to_lowercase()) {
        let word = m.as_str();
        if word.is_ascii() {
            terms.insert(word.into());
        } else {
            let chars: Vec<_> = word.chars().collect();
            terms.extend(chars.windows(2).map(|pair| pair.iter().collect::<String>()))
        }
    }
    terms
}

fn accepted(g: &GovernanceFields) -> bool {
    matches!(g.review_state.as_str(), "approved" | "auto_accepted")
}

/// Decision context is independent of generated answers and retrieval scores.
pub fn build_context_bundle(
    question: &str,
    workspace: &Path,
    top_k: usize,
) -> Result<ContextBundle> {
    let store = Store(workspace.into());
    let docs = store.by_id::<Document>()?;
    let evidence = store.by_id::<Evidence>()?;
    let captured_at = Utc::now();
    let query = terms(question);
    let mut ranked = vec![];
    for c in store.load::<Claim>()? {
        let text = format!(
            "{} {} {} {}",
            c.text,
            c.subject.as_deref().unwrap_or(""),
            c.predicate.as_deref().unwrap_or(""),
            c.object.as_deref().unwrap_or("")
        );
        let score = query.intersection(&terms(&text)).count();
        if score > 0 || query.is_empty() {
            ranked.push((score, c))
        }
    }
    ranked.sort_by(|(a, c), (b, d)| b.cmp(a).then(c.id.cmp(&d.id)));
    let mut facts = vec![];
    let mut unknowns = vec![];
    for (_, c) in ranked {
        if facts.len() >= top_k {
            break;
        }
        let reason = if !accepted(&c.governance) || c.status != "active" {
            "is not an accepted active fact"
        } else if !c.conflicts_with.is_empty() {
            "has unresolved conflicts"
        } else if c.valid_from.is_some_and(|t| t > captured_at)
            || c.valid_to.is_some_and(|t| t <= captured_at)
        {
            "is outside its validity window"
        } else if let Some((e, d)) = c.evidence_ids.iter().find_map(|id| {
            let e = evidence.get(id)?;
            let d = docs.get(&e.source_id)?;
            (accepted(&e.governance)
                && e.governance.version > 0
                && c.source_ids.contains(&e.source_id)
                && !d.hash.is_empty()
                && e.source_content_hash.as_ref() == Some(&d.hash)
                && !e.quote.trim().is_empty()
                && e.matches_span(d))
            .then_some((e, d))
        }) {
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
        if !unknowns.contains(&message) {
            unknowns.push(message)
        }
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

fn local(store: Store, q: &str, k: usize) -> Result<(Vec<QueryHit>, Vec<Evidence>)> {
    let query = tokens(q);
    if query.is_empty() {
        return Ok((vec![], vec![]));
    }
    let mut hits = vec![];
    for p in store.pages()? {
        let mut hit = QueryHit::hit("wiki", &p.id, &p.content_md, 0., vec![]);
        hit.title = Some(p.title);
        hit.path = Some(p.path);
        hits.push(hit)
    }
    hits.extend(store.load::<Claim>()?.iter().map(QueryHit::from_claim));
    let evidence = store.by_id::<Evidence>()?;
    hits.extend(evidence.values().map(QueryHit::from_evidence));
    let mut freq = HashMap::new();
    let mut stats = vec![];
    for hit in &hits {
        let words = tokens(&hit.text);
        let mut counts = HashMap::new();
        for t in &words {
            if query.contains(t) {
                *counts.entry(t.clone()).or_insert(0) += 1
            }
        }
        for term in counts.keys() {
            *freq.entry(term.clone()).or_insert(0) += 1
        }
        stats.push((words.len(), counts));
    }
    let n = hits.len() as f64;
    for (hit, (len, counts)) in hits.iter_mut().zip(stats) {
        let score = query
            .iter()
            .filter_map(|term| {
                let count = *counts.get(term)? as f64;
                Some(count * (((1. + n) / (1. + freq[term] as f64)).ln() + 1.))
            })
            .sum::<f64>()
            / (len.max(1) as f64).sqrt();
        hit.score = round4(score);
        if score > 0. {
            let lower = hit.text.to_lowercase();
            let pos = query
                .iter()
                .filter_map(|t| lower.find(t))
                .min()
                .unwrap_or(0);
            let start = lower[..pos].chars().count().saturating_sub(80);
            hit.text = normalize(&hit.text.chars().skip(start).take(360).collect::<String>());
        }
    }
    hits.retain(|h| h.score > 0.);
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    hits.truncate(k);
    let cited = hits
        .iter()
        .flat_map(|h| &h.evidence_ids)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|id| evidence.get(id).cloned())
        .collect();
    Ok((hits, cited))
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
        } else if let Some(db) = self.database() {
            db.search(q, &self.embed_texts(&[q])?[0], k, mode)?
        } else {
            local(self.store(), q, k)?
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
