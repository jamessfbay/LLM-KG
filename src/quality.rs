use super::*;
impl Settings {
    pub fn lint_workspace(&self) -> Result<Vec<LintIssue>> {
        let store = self.store();
        let pages = store.pages()?;
        let titles: HashSet<_> = pages.iter().flat_map(|p| [&p.title, &p.id]).collect();
        let mut issues = vec![];
        let mut warn = |code: &str, message: String, path: Option<&String>| {
            issues.push(LintIssue {
                code: code.into(),
                message,
                path: path.cloned(),
                severity: "warning".into(),
            })
        };
        for p in &pages {
            if p.content_md.trim().is_empty() {
                warn(
                    "empty_wiki_page",
                    "Wiki page is empty.".into(),
                    Some(&p.path),
                )
            }
            for link in &p.wikilinks {
                if !titles.contains(link) {
                    warn(
                        "broken_wikilink",
                        format!("Wikilink does not resolve: [[{link}]]"),
                        Some(&p.path),
                    )
                }
            }
        }
        let docs = store.by_id::<Document>()?;
        let claims = store.by_id::<Claim>()?;
        let ev = store.by_id::<Evidence>()?;
        let entities = store.by_id::<Entity>()?;
        for c in claims.values() {
            if c.evidence_ids.is_empty() {
                warn(
                    "claim_missing_evidence",
                    format!("Claim has no evidence: {}", c.id),
                    None,
                )
            }
            for id in &c.evidence_ids {
                if !ev.contains_key(id) {
                    warn(
                        "claim_bad_evidence_ref",
                        format!("Claim {} references {id}", c.id),
                        None,
                    )
                }
            }
        }
        for e in ev.values() {
            if matches!(
                e.source_mode.as_str(),
                "timeout_placeholder" | "failed_placeholder"
            ) || e.quote.contains("text extraction timed out")
            {
                warn(
                    "evidence_from_unreadable_pdf_page",
                    format!(
                        "Evidence {} appears to come from an unreadable PDF placeholder.",
                        e.id
                    ),
                    None,
                )
            }
            if e.page_number.is_none()
                && docs
                    .get(&e.source_id)
                    .is_some_and(|d| d.source_type == "pdf")
            {
                warn(
                    "pdf_evidence_missing_page",
                    format!("PDF evidence {} has no page_number.", e.id),
                    None,
                )
            }
        }
        for d in docs.values() {
            if let Some(c) = d.metadata.get("pdf_page_coverage") {
                let total = c["total_pages"].as_u64().unwrap_or(0);
                let text = c["text_pages"].as_u64().unwrap_or(0);
                if (text as f64) < 0.8 * total as f64 {
                    warn(
                        "low_pdf_text_coverage",
                        format!("PDF {} has text for {text}/{total} pages.", d.id),
                        Some(&d.source_path),
                    )
                }
            }
        }
        let mut names = IndexMap::new();
        for e in entities.values() {
            *names.entry(e.name.to_lowercase()).or_insert(0) += 1
        }
        for (name, n) in names {
            if n > 1 {
                warn(
                    "duplicate_entity_name",
                    format!("Duplicate entity name: {name}"),
                    None,
                )
            }
        }
        for r in store.load::<Relation>()? {
            for (key, id) in [("subject", r.subject_id), ("object", r.object_id)] {
                if !entities.contains_key(&id) {
                    warn(
                        &format!("relation_bad_{key}_ref"),
                        format!("Relation {} references missing {key} {id}", r.id),
                        None,
                    )
                }
            }
            for id in r.claim_ids {
                if !claims.contains_key(&id) {
                    warn(
                        "relation_bad_claim_ref",
                        format!("Relation {} references {id}", r.id),
                        None,
                    )
                }
            }
            for id in r.evidence_ids {
                if !ev.contains_key(&id) {
                    warn(
                        "relation_bad_evidence_ref",
                        format!("Relation {} references {id}", r.id),
                        None,
                    )
                }
            }
        }
        Ok(issues)
    }

    pub fn stats(&self) -> Result<Value> {
        let store = self.store();
        let docs = store.load::<Document>()?;
        let claims = store.load::<Claim>()?;
        let ev = store.by_id::<Evidence>()?;
        let entities = store.by_id::<Entity>()?;
        let relations = store.load::<Relation>()?;
        let noisy = entities
            .values()
            .filter(|e| {
                e.name.contains('\n')
                    || e.name.chars().count() > 80
                    || (e.name.to_uppercase() == e.name
                        && e.name.to_lowercase() != e.name
                        && e.name.split_whitespace().count() > 4)
            })
            .count();
        let valid = relations
            .iter()
            .filter(|r| {
                entities.contains_key(&r.subject_id)
                    && entities.contains_key(&r.object_id)
                    && r.evidence_ids.iter().all(|id| ev.contains_key(id))
            })
            .count();
        let with_ev = claims.iter().filter(|c| !c.evidence_ids.is_empty()).count();
        let with_page = claims
            .iter()
            .filter(|c| {
                c.evidence_ids
                    .iter()
                    .any(|id| ev.get(id).is_some_and(|e| e.page_number.is_some()))
            })
            .count();
        let noisy_ratio = if entities.is_empty() {
            json!(0)
        } else {
            json!((1000. * noisy as f64 / entities.len() as f64).round_ties_even() / 1000.)
        };
        let mut quality = json!({
            "claims_with_evidence": format!("{with_ev}/{}",claims.len()),
            "claims_with_page_numbers": format!("{with_page}/{}",claims.len()),
            "relation_validity": format!("{valid}/{}",relations.len()),
            "ocr_evidence_count": ev.values().filter(|e|e.source_mode=="ocr_text").count(),
            "noisy_entity_ratio": noisy_ratio
        });
        let coverage: Vec<_> = docs
            .iter()
            .filter(|d| d.source_type == "pdf")
            .filter_map(|d| d.metadata.get("pdf_page_coverage"))
            .collect();
        if !coverage.is_empty() {
            for key in [
                "total_pages",
                "text_pages",
                "native_pages",
                "ocr_pages",
                "timeout_pages",
                "failed_pages",
            ] {
                quality["pdf_page_coverage"][key] =
                    json!(coverage.iter().filter_map(|c| c[key].as_u64()).sum::<u64>());
            }
        }
        let mut stats = json!({
            "workspace": self.workspace,
            "wiki_pages": store.pages()?.len(),
            "graph_records": store.counts()?,
            "extraction_quality": quality
        });
        if let Some(db) = self.database() {
            stats["postgres"] = db
                .status()
                .unwrap_or_else(|e| json!({"error": e.to_string()}))
        }
        Ok(stats)
    }
}

impl Settings {
    /// Compare exact claims across documents. Surface alternative object values
    /// for review without changing any acceptance state.
    pub fn corroborate(&self, id: &str) -> Result<Value> {
        let _guard = index::read_lock(&self.workspace)?;
        let store = self.store();
        let claims = store.by_id::<Claim>()?;
        let subject = claims.get(id).context("Unknown claim")?;
        let docs = store.by_id::<Document>()?;
        let evidence = store.by_id::<Evidence>()?;
        let now = Utc::now();
        let norm = |s: &str| normalize(s).to_lowercase();
        let triple = |c: &Claim| -> Option<(String, String, String)> {
            let s = norm(c.subject.as_deref()?);
            let p = norm(c.predicate.as_deref()?);
            let o = norm(c.object.as_deref()?);
            (!s.is_empty() && !p.is_empty() && !o.is_empty()).then_some((s, p, o))
        };
        let key = triple(subject);
        let target = norm(&subject.text);
        let mut hashes = BTreeSet::new();
        let mut paths = BTreeSet::new();
        let mut matches = vec![];
        let mut alternatives = vec![];
        for c in claims.values().filter(|c| retrieval::active(c, now)) {
            let same = match (&key, triple(c)) {
                (Some((s, p, o)), Some((cs, cp, co))) if *s == cs && *p == cp => *o == co,
                _ if norm(&c.text) == target => true,
                _ => continue,
            };
            for eid in &c.evidence_ids {
                let Some(e) = evidence.get(eid) else { continue };
                let Some(d) = docs.get(&e.source_id) else {
                    continue;
                };
                if !c.source_ids.contains(&e.source_id) || !retrieval::bound(e, d) {
                    continue;
                }
                let row = json!({"claim":c.id,"source":d.id,"hash":d.hash,"evidence":e.id,"page":e.page_number,"object":c.object});
                if same {
                    hashes.insert(&d.hash);
                    paths.insert(&d.source_path);
                    matches.push(row)
                } else {
                    alternatives.push(row)
                }
            }
        }
        Ok(
            json!({"claim_id":id,"matching_evidence":matches,"distinct_hashes":hashes.len(),
            "distinct_paths":paths.len(),"multiple_sources":hashes.len()>1 && paths.len()>1,
            "other_values_for_review":alternatives}),
        )
    }
}
