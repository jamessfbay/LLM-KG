use super::*;

impl Evidence {
    // Offsets in CLAW records count Unicode code points, not UTF-8 bytes.
    pub fn matches_span(&self, doc: &Document) -> bool {
        let (Some(start), Some(end)) = (self.quote_start, self.quote_end) else {
            return false;
        };
        end > start
            && self.quote.chars().count() == end - start
            && doc
                .content
                .chars()
                .skip(start)
                .take(end - start)
                .eq(self.quote.chars())
    }
}

impl Settings {
    pub fn ingest_source(&self, path: &Path) -> Result<IngestResult> {
        if path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("json"))
        {
            let payload: Value = serde_json::from_slice(&fs::read(path)?)?;
            ensure!(
                payload["format"] == "llm-kg-import",
                "Unsupported JSON format"
            );
            return self.ingest_import_payload(path, &payload);
        }
        self.ingest_with(path, self.llm()?.as_ref())
    }

    pub fn ingest_with(&self, path: &Path, llm: &dyn LanguageModel) -> Result<IngestResult> {
        let mut document = readers::read_source(path, self)?;
        layout::annotate(&mut document);
        let text_units = readers::chunk_document(&document, 1800, 180)?;
        let (wiki_page, mut k) = chunks::extract(&document, llm)?;
        let mut proposals = vec![];
        let previous: HashSet<_> = self
            .store()
            .load::<Document>()?
            .into_iter()
            .filter(|d| d.source_path == document.source_path && d.hash != document.hash)
            .map(|d| d.id)
            .collect();
        if !previous.is_empty() {
            for c in self.store().load::<Claim>()? {
                if c.source_ids.iter().any(|id| previous.contains(id)) {
                    let change = json!({
                        "title": format!("Review outdated claim after source update: {}",c.id),
                        "rationale": format!("Source path changed hash: {}",document.source_path),
                        "status": "outdated",
                        "proposal_status": "pending_review"
                    });
                    proposals.push(self.propose("claim", &c.id, change, Some("retire_claim"))?);
                }
            }
        }
        self.govern(&mut k, &mut proposals)?;
        let wiki_pages = wiki::compile(&wiki_page, &k)?;
        let message = format!(
            "ingested `{}` as `{}` with {} claims, {} entities, {} relations",
            document.source_path,
            wiki_page.path,
            k.claims.len(),
            k.entities.len(),
            k.relations.len()
        );
        let result = IngestResult {
            ingest_status: "ingested".into(),
            source_format: None,
            request_id: None,
            document,
            text_units,
            wiki_page,
            wiki_pages,
            claims: k.claims,
            evidence: k.evidence,
            entities: k.entities,
            relations: k.relations,
            proposals,
        };
        self.persist(&result, &[], &message)?;
        Ok(result)
    }

    fn persist(&self, r: &IngestResult, extra: &[Document], message: &str) -> Result<()> {
        let import = r.source_format.is_some();
        if let Some(db) = self.database() {
            let embeddings = self.embeddings(r)?;
            db.upsert_ingest(r, extra, &embeddings)?;
        }
        let store = self.store();
        let _write = index::write_lock(&store.0)?;
        timeline::baseline(&store)?;
        store.publish(&r.wiki_pages, message)?;
        let mut docs = vec![r.document.clone()];
        docs.extend_from_slice(extra);
        store.upsert_locked(&docs)?;
        store.upsert_locked(&r.wiki_pages)?;
        if !import || !r.claims.is_empty() {
            store.upsert_locked(&r.claims)?
        }
        if !import || !r.evidence.is_empty() {
            store.upsert_locked(&r.evidence)?
        }
        if !import || !r.entities.is_empty() {
            store.upsert_locked(&r.entities)?;
            store.upsert_locked(&r.relations)?
        }
        timeline::record(&store, &docs, &r.claims, &r.evidence)
    }

    pub fn ingest_import_payload(&self, path: &Path, p: &Value) -> Result<IngestResult> {
        let request = string(&p["request_id"]);
        let request = if request.is_empty() {
            path.file_stem()
                .and_then(|v| v.to_str())
                .context("Missing import request ID")?
        } else {
            request
        };
        ensure!(
            !request.contains(['/', '\\', '\0']),
            "Unsafe import request ID"
        );
        let mut docs: Vec<Document> = from_value(p.get("documents").cloned().unwrap_or(json!([])))?;
        for doc in &mut docs {
            layout::annotate(doc);
        }
        let mut claims = import_rows::<Claim>(p, "claims")?;
        let mut evidence = import_rows::<Evidence>(p, "evidence")?;
        let by_id: HashMap<_, _> = docs.iter().map(|d| (&d.id, d)).collect();
        let mut accepted = HashSet::new();
        for e in &mut evidence {
            if let Some(d) = by_id.get(&e.source_id)
                && layout::bind(e, d)
            {
                e.source_content_hash = Some(d.hash.clone());
                accepted.insert(e.id.clone());
            } else {
                e.governance.review_state = "pending_review".into();
                e.governance.governance_notes =
                    Some("Imported evidence lacks a valid immutable exact-quote binding.".into());
            }
        }
        for c in &mut claims {
            if c.evidence_ids.is_empty() || c.evidence_ids.iter().any(|id| !accepted.contains(id)) {
                c.governance.review_state = "pending_review".into();
                c.status = "uncertain".into()
            }
        }
        let key = format!("llm-claw-import:{request}");
        let title = format!("LLM-CLAW Evidence Import {request}");
        let missing = p.get("missing_data").cloned().unwrap_or(json!([]));
        let actions = p
            .get("recommended_next_actions")
            .cloned()
            .unwrap_or(json!([]));
        let counts = json!({
            "documents": docs.len(),
            "claims": claims.len(),
            "evidence": evidence.len(),
            "missing_data": missing,
            "recommended_next_actions": actions
        });
        let mut summary = counts.clone();
        summary["format"] = json!("llm-kg-import");
        summary["request_id"] = json!(request);
        for key in ["claims", "evidence"] {
            summary[key] = json!(p[key].as_array().map_or(0, Vec::len))
        }
        let content = governance::ascii_json(&serde_json::to_string_pretty(&summary)?);
        let document: Document = from_value(json!({
            "id": stable_id("doc",&key),
            "title": title,
            "source_path": path,
            "source_type": "txt",
            "content": content,
            "hash": stable_id("hash",&content),
            "metadata": {"format": "llm-kg-import", "request_id": request}
        }))?;
        let mut body = format!(
            "# {title}\n\nsource_id: `{}`\n\n## Import Summary\n\n- Documents: {}\n- Claims: {}\n- Evidence records: {}\n- Missing data: {}\n- Recommended next actions: {}\n",
            document.id,
            docs.len(),
            claims.len(),
            evidence.len(),
            missing.as_array().map_or(0, Vec::len),
            actions.as_array().map_or(0, Vec::len)
        );
        for (label, list) in [
            ("Missing Data", &missing),
            ("Recommended Next Actions", &actions),
        ] {
            if let Some(items) = list.as_array()
                && !items.is_empty()
            {
                body.push_str(&format!("\n## {label}\n\n"));
                for v in items {
                    body.push_str(&format!(
                        "- {}\n",
                        v.as_str()
                            .map(String::from)
                            .unwrap_or_else(|| v.to_string())
                    ))
                }
            }
        }
        let ids: Vec<_> = std::iter::once(&document.id)
            .chain(docs.iter().map(|d| &d.id))
            .collect();
        let wiki_page: WikiPage = from_value(json!({
            "id": stable_id("wiki",&key),
            "title": title,
            "page_type": "source",
            "path": format!("wiki/sources/llm-claw-import-{request}.md"),
            "content_md": body,
            "source_ids": ids,
            "tags": ["llm-claw-import"]
        }))?;
        let message = format!(
            "ingested LLM-CLAW import `{}` as `{}` with {} documents, {} claims, {} evidence records",
            path.display(),
            wiki_page.path,
            docs.len(),
            claims.len(),
            evidence.len()
        );
        let (entities, relations) = self.import_graph(&claims, &evidence)?;
        let result = IngestResult {
            ingest_status: if claims.is_empty() || evidence.is_empty() {
                "empty_import"
            } else {
                "ingested"
            }
            .into(),
            source_format: Some("llm-kg-import".into()),
            request_id: Some(request.into()),
            document,
            text_units: vec![],
            wiki_pages: vec![wiki_page.clone()],
            wiki_page,
            claims,
            evidence,
            entities,
            relations,
            proposals: vec![],
        };
        self.persist(&result, &docs, &message)?;
        let audit: AuditEvent = from_value(json!({
            "id": stable_id("audit",&key),
            "event_type": "create",
            "target_type": "llm_claw_import",
            "target_id": request,
            "source": "llm-claw",
            "after": counts
        }))?;
        self.save(&audit)?;
        Ok(result)
    }

    // Only explicit triples can produce import edges. Each edge is scoped
    // to its own claim so independent sources do not overwrite one another.
    fn import_graph(
        &self,
        claims: &[Claim],
        evidence: &[Evidence],
    ) -> Result<(Vec<Entity>, Vec<Relation>)> {
        let ev: HashMap<_, _> = evidence.iter().map(|e| (&e.id, e)).collect();
        let mut entities = IndexMap::<String, Entity>::new();
        let mut edges = vec![];
        let schema = self.ontology();
        let now = Utc::now();
        for c in claims.iter().filter(|c| retrieval::active(c, now)) {
            let (Some(s), Some(p), Some(o)) = (&c.subject, &c.predicate, &c.object) else {
                continue;
            };
            if s.trim().is_empty() || o.trim().is_empty() || !schema.relation_predicates.contains(p)
            {
                continue;
            }
            let refs: Vec<_> = c
                .evidence_ids
                .iter()
                .filter(|id| {
                    ev.get(id).is_some_and(|e| {
                        retrieval::accepted(&e.governance)
                            && e.governance.version > 0
                            && c.source_ids.contains(&e.source_id)
                    })
                })
                .collect();
            if refs.is_empty() {
                continue;
            }
            let [a, b] =
                [s, o].map(|name| stable_id("claw_entity", &normalize(name).to_lowercase()));
            for (name, id) in [(s, &a), (o, &b)] {
                if let Some(e) = entities.get_mut(id) {
                    for source in &c.source_ids {
                        if !e.source_ids.contains(source) {
                            e.source_ids.push(source.clone());
                        }
                    }
                } else {
                    entities.insert(id.clone(),from_value(json!({"id":id,"name":name,"entity_type":"concept","source_ids":c.source_ids}))?);
                }
            }
            edges.push(from_value(json!({"id":stable_id("claw_rel",&c.id),"subject_id":a,"object_id":b,"predicate":p,"claim_ids":[c.id],"evidence_ids":refs,"confidence":c.confidence,"valid_from":c.valid_from,"valid_to":c.valid_to}))?);
        }
        Ok((entities.into_values().collect(), edges))
    }

    pub fn ontology(&self) -> OntologySchema {
        OntologySchema {
            id: self.ontology_profile.clone(),
            entity_types: [
                "concept",
                "organization",
                "person",
                "project",
                "document",
                "policy",
                "event",
                "jurisdiction",
                "risk",
                "location",
            ]
            .map(str::to_owned)
            .into(),
            relation_predicates: [
                "related_to",
                "supports",
                "contradicts",
                "requires",
                "required",
                "limits",
                "limited",
                "affects",
                "affected_by",
                "part_of",
                "mentions",
                "updates",
                "opposes",
                "constrains",
                "enables",
                "is",
            ]
            .map(str::to_owned)
            .into(),
            require_claim_evidence: self.governance_enforce_evidence,
            require_relation_trace: self.governance_enforce_relation_trace,
            updated_at: Utc::now(),
        }
    }

    fn govern(&self, k: &mut Knowledge, proposals: &mut Vec<UpdateProposalDraft>) -> Result<()> {
        let schema = self.ontology();
        let ev: HashSet<_> = k.evidence.iter().map(|v| &v.id).collect();
        for e in &mut k.entities {
            if let Some(issue) = schema.validate_entity(e).first() {
                e.governance.review_state = "pending_review".into();
                e.governance.governance_notes = Some(issue.message.clone());
                proposals.push(self.create_proposal(
                    "entity",
                    &e.id,
                    json!({
                        "title": format!("Review entity ontology: {}",e.name),
                        "rationale": e.governance.governance_notes,
                        "entity_type": e.entity_type,
                        "proposal_status": "pending_review"
                    }),
                )?);
            }
        }
        let entities: HashSet<_> = k.entities.iter().map(|e| e.id.as_str()).collect();
        for c in std::mem::take(&mut k.claims) {
            let missing: BTreeSet<_> = c.evidence_ids.iter().filter(|x| !ev.contains(*x)).collect();
            if schema.require_claim_evidence && (c.evidence_ids.is_empty() || !missing.is_empty()) {
                proposals.push(self.create_proposal(
                    "claim",
                    &c.id,
                    json!({
                        "title": format!("Claim needs evidence: {}",c.id),
                        "rationale": "Extracted claim did not include traceable evidence.",
                        "text": c.text,
                        "evidence_ids": c.evidence_ids,
                        "missing_evidence_ids": missing,
                        "proposal_status": "need_more_evidence"
                    }),
                )?);
            } else {
                k.claims.push(c)
            }
        }
        let claims: HashSet<_> = k.claims.iter().map(|c| &c.id).collect();
        for mut r in std::mem::take(&mut k.relations) {
            let checks = schema.validate_relation(&r, &entities);
            let (unknown, missing): (Vec<_>, Vec<_>) = checks
                .into_iter()
                .partition(|issue| issue.code == "unknown_relation_predicate");
            let mut issues: Vec<_> = missing.into_iter().map(|issue| issue.message).collect();
            for (label, refs, ids) in [
                ("claims", &r.claim_ids, &claims),
                ("evidence", &r.evidence_ids, &ev),
            ] {
                let missing: Vec<_> = refs
                    .iter()
                    .filter(|x| !ids.contains(*x))
                    .cloned()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                if !missing.is_empty() {
                    issues.push(format!("Missing {label}: {}", missing.join(", ")))
                }
            }
            if r.claim_ids.is_empty() && r.evidence_ids.is_empty() {
                issues.push("Relation has no claim or evidence trace.".into())
            }

            if schema.require_relation_trace && !issues.is_empty() {
                if let Some(issue) = unknown.first() {
                    issues.insert(0, issue.message.clone())
                }
                proposals.push(self.create_proposal(
                    "relation",
                    &r.id,
                    json!({
                        "title": format!("Relation needs trace review: {}",r.id),
                        "rationale": issues.join("; "),
                        "predicate": r.predicate,
                        "claim_ids": r.claim_ids,
                        "evidence_ids": r.evidence_ids,
                        "proposal_status": "pending_review"
                    }),
                )?);
                continue;
            }
            if let Some(issue) = unknown.first() {
                r.governance.review_state = "pending_review".into();
                r.governance.governance_notes = Some(issue.message.clone());
                proposals.push(self.create_proposal(
                    "relation",
                    &r.id,
                    json!({
                        "title": format!("Review relation ontology: {}",r.id),
                        "rationale": r.governance.governance_notes,
                        "predicate": r.predicate,
                        "proposal_status": "pending_review"
                    }),
                )?);
            }
            k.relations.push(r);
        }
        Ok(())
    }
}

fn import_rows<T: serde::de::DeserializeOwned>(p: &Value, key: &str) -> Result<Vec<T>> {
    let Some(rows) = p.get(key) else {
        return Ok(vec![]);
    };
    Ok(rows
        .as_array()
        .context("Import records must be arrays")?
        .iter()
        .filter(|v| !string(&v["id"]).is_empty())
        .cloned()
        .map(from_value)
        .collect::<Result<_, _>>()?)
}
