use super::*;

// Keep identifiers compatible with json.dumps(sort_keys=True) used by existing workspaces.
pub(crate) fn ascii_json(s: &str) -> String {
    let mut out = String::new();
    for unit in s.encode_utf16() {
        if unit < 127 {
            out.push(unit as u8 as char)
        } else {
            out.push_str(&format!("\\u{unit:04x}"))
        }
    }
    out
}

fn canonical(v: &Value) -> String {
    match v {
        Value::Object(map) => format!(
            "{{{}}}",
            map.iter()
                .map(|(k, v)| format!("{}: {}", canonical(&json!(k)), canonical(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Array(a) => format!(
            "[{}]",
            a.iter().map(canonical).collect::<Vec<_>>().join(", ")
        ),
        _ => ascii_json(&v.to_string()),
    }
}

fn issue(code: &str, msg: impl Into<String>) -> VerificationIssue {
    VerificationIssue {
        code: code.into(),
        message: msg.into(),
        severity: "error".into(),
    }
}

fn warn(code: &str, msg: impl Into<String>) -> VerificationIssue {
    VerificationIssue {
        severity: "warning".into(),
        ..issue(code, msg)
    }
}

fn node(kind: &str, v: Value) -> Result<TraceNode> {
    let text = match kind {
        "claim" => v["text"].clone(),
        "evidence" => v["quote"].clone(),
        "relation" => json!(format!(
            "{} -> {} -> {}",
            string(&v["subject_id"]),
            string(&v["predicate"]),
            string(&v["object_id"])
        )),
        _ => Value::Null,
    };
    Ok(from_value(json!({
        "kind": kind,
        "id": v["id"],
        "title": v["name"],
        "text": text,
        "metadata": v
    }))?)
}

impl Settings {
    fn object(&self, kind: &str, id: &str) -> Result<Option<Value>> {
        let v = match kind {
            "claim" => json!(self.get::<Claim>(id)?),
            "entity" => json!(self.get::<Entity>(id)?),
            "evidence" => json!(self.get::<Evidence>(id)?),
            "relation" => json!(self.get::<Relation>(id)?),
            "wiki_page" => json!(self.get::<WikiPage>(id)?),
            _ => bail!("Unsupported target type: {kind}"),
        };
        Ok((!v.is_null()).then_some(v))
    }

    fn evidence_many(&self, ids: &[String]) -> Result<Vec<Evidence>> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        if let Some(db) = self.database() {
            let rows = db.evidence(ids)?;
            if !rows.is_empty() {
                return Ok(rows);
            }
        }
        Ok(self
            .store()
            .load::<Evidence>()?
            .into_iter()
            .filter(|e| ids.contains(&e.id))
            .collect())
    }

    pub fn verify_claim(&self, id: &str) -> Result<VerificationResult> {
        self.verify_object("claim", id)
    }

    pub fn verify_object(&self, kind: &str, id: &str) -> Result<VerificationResult> {
        let mut result: VerificationResult =
            from_value(json!({"target_type": kind, "target_id": id, "valid": false}))?;
        let issues = &mut result.issues;
        let Some(v) = self.object(kind, id)? else {
            issues.push(if kind == "claim" {
                issue("claim_not_found", format!("Claim not found: {id}"))
            } else {
                issue("object_not_found", format!("{kind} not found: {id}"))
            });
            return Ok(result);
        };
        result.review_state = v["review_state"].as_str().map(str::to_owned);
        result.confidence = v["confidence"].as_f64();
        let ids = strings(&v["evidence_ids"]);
        match kind {
            "claim" => {
                if ids.is_empty() {
                    issues.push(issue(
                        "claim_missing_evidence",
                        "Claim has no evidence IDs.",
                    ))
                }
                let state = string(&v["review_state"]);
                if matches!(state, "rejected" | "superseded") {
                    issues.push(warn(
                        &format!("claim_{state}"),
                        format!("Claim review_state is {state}."),
                    ))
                }
            }
            "relation" => {
                for key in ["subject", "object"] {
                    let eid = string(&v[format!("{key}_id")]);
                    if self.get::<Entity>(eid)?.is_none() {
                        issues.push(issue(
                            &format!("relation_missing_{key}"),
                            format!("Missing {key} entity: {eid}"),
                        ))
                    }
                }
                let claims = strings(&v["claim_ids"]);
                if claims.is_empty() && ids.is_empty() {
                    issues.push(issue(
                        "relation_missing_trace",
                        "Relation has no claim or evidence trace.",
                    ))
                }
                for cid in claims {
                    if self.get::<Claim>(&cid)?.is_none() {
                        issues.push(issue(
                            "relation_bad_claim_ref",
                            format!("Missing claim: {cid}"),
                        ))
                    }
                }
            }
            "entity" if strings(&v["source_ids"]).is_empty() => {
                issues.push(warn("entity_missing_source", "Entity has no source IDs."))
            }
            "wiki_page" if string(&v["content_md"]).trim().is_empty() => {
                issues.push(issue("wiki_page_empty", "Wiki page content is empty."))
            }
            "evidence" => {
                let e: Evidence = from_value(v)?;
                if e.source_id.is_empty() {
                    issues.push(issue(
                        "evidence_missing_source",
                        "Evidence has no source ID.",
                    ))
                }
                if e.quote.trim().is_empty() {
                    issues.push(issue("evidence_missing_quote", "Evidence quote is empty."))
                }
                match self.get::<Document>(&e.source_id)? {
                    None => issues.push(issue(
                        "evidence_missing_document",
                        "Evidence source document was not found.",
                    )),
                    Some(d) if e.source_content_hash.as_ref() != Some(&d.hash) => {
                        issues.push(issue(
                            "evidence_hash_mismatch",
                            "Evidence hash does not match its source document.",
                        ))
                    }
                    Some(_) if e.quote_start.is_none() || e.quote_end.is_none() => {
                        issues.push(issue(
                            "evidence_missing_span",
                            "Evidence quote has no exact source span.",
                        ))
                    }
                    Some(d) if !e.matches_span(&d) => issues.push(issue(
                        "evidence_quote_mismatch",
                        "Evidence quote does not match its source span.",
                    )),
                    _ => (),
                }
                result.evidence.push(e)
            }
            _ => (),
        }
        if !ids.is_empty() {
            result.evidence = self.evidence_many(&ids)?;
            for eid in ids.into_iter().collect::<BTreeSet<_>>() {
                if !result.evidence.iter().any(|e| e.id == eid) {
                    let label = if kind == "claim" {
                        "Claim references missing evidence"
                    } else {
                        "Missing evidence"
                    };
                    issues.push(issue(
                        &format!("{kind}_bad_evidence_ref"),
                        format!("{label}: {eid}"),
                    ))
                }
            }
        }
        result.valid = !issues.iter().any(|i| i.severity == "error");
        Ok(result)
    }

    pub fn trace_object(&self, kind: &str, id: &str) -> Result<TraceResult> {
        let mut result = TraceResult {
            target_type: kind.into(),
            target_id: id.into(),
            nodes: vec![],
            gaps: vec![],
        };
        let Some(v) = self.object(kind, id)? else {
            result
                .gaps
                .push(issue("object_not_found", format!("{kind} not found: {id}")));
            return Ok(result);
        };
        let nodes = &mut result.nodes;
        let gaps = &mut result.gaps;
        nodes.push(node(kind, v.clone())?);
        let sources = if kind == "evidence" {
            vec![string(&v["source_id"]).into()]
        } else if kind == "claim" {
            strings(&v["source_ids"])
        } else {
            vec![]
        };
        for sid in sources {
            nodes.push(from_value(json!({"kind": "source", "id": sid}))?)
        }
        if kind == "relation" {
            for eid in [string(&v["subject_id"]), string(&v["object_id"])] {
                if let Some(e) = self.get::<Entity>(eid)? {
                    nodes.push(node("entity", json!(e))?)
                } else {
                    gaps.push(issue(
                        "relation_missing_entity",
                        format!("Missing entity: {eid}"),
                    ))
                }
            }
            for cid in strings(&v["claim_ids"]) {
                if let Some(c) = self.get::<Claim>(&cid)? {
                    nodes.push(node("claim", json!(c))?)
                }
            }
        }
        let ids = strings(&v["evidence_ids"]);
        let evidence = self.evidence_many(&ids)?;
        for e in &evidence {
            nodes.push(node("evidence", json!(e))?)
        }
        for eid in ids.into_iter().collect::<BTreeSet<_>>() {
            if !evidence.iter().any(|e| e.id == eid) {
                gaps.push(issue(
                    "missing_evidence",
                    format!("Evidence not found: {eid}"),
                ))
            }
        }
        if kind == "claim" {
            let mut relations = if let Some(db) = self.database() {
                db.relations_for_claim(id)?
            } else {
                vec![]
            };
            if relations.is_empty() {
                relations = self
                    .store()
                    .load::<Relation>()?
                    .into_iter()
                    .filter(|r| r.claim_ids.iter().any(|i| i == id))
                    .collect()
            }
            for r in relations {
                nodes.push(node("relation", json!(r))?)
            }
        }
        Ok(result)
    }

    fn audit(
        &self,
        event: &str,
        kind: &str,
        id: &str,
        before: Value,
        after: Value,
    ) -> Result<String> {
        let audit: AuditEvent = from_value(json!({
            "id": stable_id("audit",&canonical(&json!([event,kind,id,before,after]))),
            "event_type": event,
            "target_type": kind,
            "target_id": id,
            "before": before,
            "after": after
        }))?;
        self.save(&audit)?;
        Ok(audit.id)
    }

    pub fn create_proposal(
        &self,
        kind: &str,
        id: &str,
        change: Value,
    ) -> Result<UpdateProposalDraft> {
        self.propose(kind, id, change, None)
    }
    pub(crate) fn propose(
        &self,
        kind: &str,
        id: &str,
        change: Value,
        ty: Option<&str>,
    ) -> Result<UpdateProposalDraft> {
        ensure!(change.is_object(), "Expected a change object");
        let ty = ty.unwrap_or(match kind {
            "entity" => "merge_entity",
            "relation" => "update_relation",
            "wiki_page" => "update_wiki_page",
            "evidence" => "add_evidence",
            _ => "update_claim",
        });
        let mut ids = strings(&change["evidence_ids"]);
        if ids.is_empty()
            && kind == "claim"
            && let Some(c) = self.get::<Claim>(id)?
        {
            ids = c.evidence_ids
        }
        let field = |k: &str, fallback: String| {
            change[k]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or(fallback)
        };
        let proposal: UpdateProposalDraft = from_value(json!({
            "id": stable_id("prop",&canonical(&json!([kind,id,change]))),
            "proposal_type": ty,
            "target_type": kind,
            "target_id": id,
            "title": field("title",format!("Proposed {ty} for {kind} {id}")),
            "rationale": field("rationale","Generated by LLM-KG evidence governance workflow.".into()),
            "evidence_ids": ids,
            "proposed_change": change,
            "confidence": change.get("confidence").unwrap_or(&json!(0.5)),
            "status": field("proposal_status","draft".into())
        }))?;
        self.save(&proposal)?;
        self.audit("proposal", kind, id, Value::Null, json!(proposal))?;
        Ok(proposal)
    }

    pub fn export_proposal(&self, id: &str) -> Result<UpdateProposalDraft> {
        let p = self
            .get::<UpdateProposalDraft>(id)?
            .with_context(|| format!("Proposal not found: {id}"))?;
        self.audit(
            "export",
            &p.target_type,
            p.target_id.as_deref().unwrap_or(id),
            Value::Null,
            json!(p),
        )?;
        Ok(p)
    }

    pub fn import_kee_decision(&self, d: &Value) -> Result<Value> {
        let id = d["proposal_id"]
            .as_str()
            .or(d["id"].as_str())
            .unwrap_or("unknown");
        let event = self.audit("update", "kee_decision", id, Value::Null, d.clone())?;
        Ok(json!({"status": "imported", "audit_event_id": event, "proposal_id": id}))
    }

    pub fn apply_kee_plan(&self, plan: &Value) -> Result<ApplyResult> {
        self.apply_update_plan(plan)
    }

    pub fn apply_update_plan(&self, p: &Value) -> Result<ApplyResult> {
        let rejected = |msg: &str| {
            Ok(ApplyResult {
                status: "rejected".into(),
                message: msg.into(),
                audit_event_ids: vec![],
            })
        };
        let payload = &p["payload"];
        if p["approved"] != true
            && payload["approved"] != true
            && !["status", "decision"].iter().any(|k| {
                matches!(
                    string(&p[k]).to_lowercase().as_str(),
                    "approved" | "auto_apply" | "applied"
                )
            })
        {
            return rejected("Update plan is not approved by LLM-KEE.");
        }
        let kind = string(&p["target_type"]);
        let id = string(&p["target_id"]);
        let fields = match kind {
            "claim" => "text source_ids evidence_ids subject predicate object confidence status",
            "relation" => {
                "subject_id predicate object_id claim_ids evidence_ids confidence valid_from valid_to"
            }
            "entity" => "name entity_type aliases description source_ids",
            "evidence" => "source_id quote page_number url section confidence",
            "wiki_page" => "title page_type path content_md source_ids wikilinks tags",
            _ => "",
        };
        if fields.is_empty() || id.is_empty() {
            return rejected(
                "Only approved claim/relation/entity/evidence/wiki_page update plans are supported.",
            );
        }
        let _guard = storage::lock(&self.workspace.join(".llm_kg/apply.lock"), true)?;
        let Some(before) = self.object(kind, id)? else {
            return rejected(&format!("{kind} not found: {id}"));
        };
        let change = payload
            .get("change")
            .filter(|x| x.as_object().is_some_and(|m| !m.is_empty()))
            .unwrap_or(&payload["proposed_change"]);
        let change = change
            .get("new_value")
            .filter(|x| x.is_object())
            .unwrap_or(change);
        let mut v = before.clone();
        for f in fields.split_whitespace().chain([
            "governance_notes",
            "supersedes_id",
            "superseded_by_id",
        ]) {
            if let Some(value) = change.get(f) {
                v[f] = value.clone()
            }
        }
        let op = p["operation"]
            .as_str()
            .unwrap_or(string(&p["proposal_type"]))
            .to_lowercase();
        let retire = op.starts_with("retire_") || change["review_state"] == "superseded";
        if retire && kind == "claim" {
            v["status"] = json!("outdated")
        }
        v["review_state"] = json!(if retire { "superseded" } else { "approved" });
        v["version"] = json!(
            before["version"]
                .as_u64()
                .context("Missing version")?
                .checked_add(1)
                .context("Version overflow")?
        );
        v["updated_at"] = json!(Utc::now());
        v["updated_by"] = json!("llm-kee");
        let db_event = match kind {
            "claim" => self.apply_record::<Claim>(kind, &before, &v)?,
            "relation" => self.apply_record::<Relation>(kind, &before, &v)?,
            "entity" => self.apply_record::<Entity>(kind, &before, &v)?,
            "evidence" => self.apply_record::<Evidence>(kind, &before, &v)?,
            _ => {
                let page: WikiPage = from_value(v.clone())?;
                self.store().save_page(&page)?;
                self.apply_record::<WikiPage>(kind, &before, &v)?
            }
        };
        let mut ids = vec![self.audit("apply", kind, id, before, v)?];
        ids.extend(db_event);
        Ok(ApplyResult {
            status: "applied".into(),
            message: format!("Applied approved update plan to {kind} {id}."),
            audit_event_ids: ids,
        })
    }

    fn apply_record<T: Record>(
        &self,
        kind: &str,
        before: &Value,
        v: &Value,
    ) -> Result<Option<String>> {
        let item: T = from_value(v.clone())?;
        let event = self
            .database()
            .map(|db| db.apply(kind, &item, before))
            .transpose()?;
        self.store().upsert(&[item])?;
        Ok(event)
    }
}
