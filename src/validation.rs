use super::*;
use std::{env, time::Duration};

pub trait ClaimValidator {
    fn validate(&self, provider: &str, items: &[Value]) -> Result<CrossValidationProviderResult>;
}

impl ClaimValidator for Settings {
    fn validate(&self, provider: &str, items: &[Value]) -> Result<CrossValidationProviderResult> {
        let prompt = format!(
            "{}{}",
            self.prompt("cross_validate")?,
            serde_json::to_string_pretty(items)?
        );
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(90))
            .build()?;
        let (response, model, path, usage_key, keys) = match provider {
            "gemini" => {
                let key = env::var("GOOGLE_GEMINI_API_KEY")
                    .or_else(|_| env::var("GEMINI_API_KEY"))
                    .context("GOOGLE_GEMINI_API_KEY is not set.")?;
                let url = format!(
                    "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent",
                    self.gemini_model
                );
                let req = client.post(url).header("x-goog-api-key", key).json(&json!({
                    "contents": [{"parts": [{"text": prompt}]}],
                    "generationConfig": {"response_mime_type": "application/json", "temperature": 0.0}
                }));
                (
                    req,
                    &self.gemini_model,
                    "/candidates/0/content/parts/0/text",
                    "usageMetadata",
                    [
                        "promptTokenCount",
                        "candidatesTokenCount",
                        "totalTokenCount",
                    ],
                )
            }
            "xai" => {
                let key = env::var("XAI_API_KEY").context("XAI_API_KEY is not set.")?;
                let req = client
                    .post("https://api.x.ai/v1/chat/completions")
                    .bearer_auth(key)
                    .json(&json!({
                        "model": self.xai_model,
                        "messages": [{"role":"user","content":prompt}],
                        "temperature": 0,
                        "response_format": {"type": "json_object"}
                    }));
                (
                    req,
                    &self.xai_model,
                    "/choices/0/message/content",
                    "usage",
                    ["prompt_tokens", "completion_tokens", "total_tokens"],
                )
            }
            _ => bail!("Unsupported or unconfigured validator provider: {provider}"),
        };
        let data: Value = response.send()?.error_for_status()?.json()?;
        let text = data
            .pointer(path)
            .and_then(Value::as_str)
            .context("Missing validator response")?;
        let start = text.find('{').context("Missing validation JSON")?;
        let end = text
            .rfind('}')
            .filter(|&end| end >= start)
            .context("Incomplete validation JSON")?;
        let parsed: Value = serde_json::from_str(&text[start..=end])?;
        let usage = &data[usage_key];
        let counts = usage.as_object().filter(|obj| !obj.is_empty()).map(|_| {
            let [a, b, c] = keys.map(|k| usage[k].as_u64().unwrap_or(0));
            json!({"input_tokens": a, "output_tokens": b, "total_tokens": c})
        });
        Ok(from_value(json!({
            "provider": provider,
            "model": model,
            "items": parsed.get("items").unwrap_or(&json!([])),
            "summary": parsed.get("summary").unwrap_or(&json!({})),
            "usage": counts
        }))?)
    }
}

impl Settings {
    pub fn cross_validate_claims(
        &self,
        providers: Option<&str>,
        limit: Option<usize>,
        out: Option<&Path>,
    ) -> Result<CrossValidationRun> {
        self.validate_with(providers, limit, out, self)
    }

    pub fn validate_with(
        &self,
        providers: Option<&str>,
        limit: Option<usize>,
        out: Option<&Path>,
        validator: &dyn ClaimValidator,
    ) -> Result<CrossValidationRun> {
        let mut seen = HashSet::new();
        let providers: Vec<String> = providers
            .unwrap_or(&self.validation_providers)
            .split(',')
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty() && seen.insert(s.clone()))
            .collect();
        let mut claims = self.store().load::<Claim>()?;
        if let Some(n) = limit {
            claims.truncate(n)
        }
        let ev = self.store().by_id::<Evidence>()?;
        let items = claims
            .iter()
            .map(|c| {
                let evidence: Vec<_> = c
                    .evidence_ids
                    .iter()
                    .filter_map(|id| ev.get(id))
                    .map(|e| {
                        json!({
                            "evidence_id": e.id,
                            "quote": e.quote,
                            "page_number": e.page_number,
                            "source_mode": e.source_mode,
                            "confidence": e.confidence
                        })
                    })
                    .collect();
                json!({
                    "claim_id": c.id,
                    "claim": c.text,
                    "subject": c.subject,
                    "predicate": c.predicate,
                    "object": c.object,
                    "evidence": evidence
                })
            })
            .collect::<Vec<_>>();
        let mut results = vec![];
        for name in &providers {
            let model = match name.as_str() {
                "gemini" => Some(&self.gemini_model),
                "xai" => Some(&self.xai_model),
                _ => None,
            };
            let result = match validator.validate(name, &items) {
                Ok(mut r) => {
                    r.provider = name.clone();
                    r
                }
                Err(e) => from_value(json!({
                    "provider": name,
                    "model": model,
                    "status": "error",
                    "error": e.to_string()
                }))?,
            };
            results.push(result);
        }
        let mut consensus = vec![];
        for claim in &claims {
            let mut validators = vec![];
            let mut supported = vec![];
            let mut flagged = vec![];
            let mut issues = vec![];
            for r in results.iter().filter(|r| r.status == "ok") {
                let Some(item) = r.items.iter().find(|item| item.claim_id == claim.id) else {
                    continue;
                };
                validators.push(&r.provider);
                if item.supported
                    && item.support_level == "full"
                    && item.citation_ok
                    && item.planning_fact_ok
                {
                    supported.push(&r.provider)
                } else {
                    flagged.push(&r.provider);
                    if item.issues.is_empty() {
                        issues.push(format!("{}: {}", r.provider, item.support_level))
                    } else {
                        issues.extend(item.issues.iter().map(|s| format!("{}: {s}", r.provider)))
                    }
                }
            }
            let verdict = if validators.is_empty() && results.iter().any(|r| r.status == "error") {
                "error"
            } else if !flagged.is_empty() {
                if supported.is_empty() {
                    "rejected"
                } else {
                    "needs_review"
                }
            } else if validators.len() >= 2 {
                "accepted"
            } else {
                if !validators.is_empty() {
                    issues.push(
                        "At least two independent successful validators are required for consensus"
                            .into(),
                    )
                }
                "needs_review"
            };
            consensus.push(from_value(json!({
                "claim_id": claim.id,
                "verdict": verdict,
                "validators": validators,
                "supported_by": supported,
                "flagged_by": flagged,
                "issues": issues
            }))?);
        }
        let created_at = Utc::now();
        let run = CrossValidationRun {
            id: stable_id(
                "cv",
                &format!(
                    "{}:{}:{}",
                    self.workspace.display(),
                    created_at.to_rfc3339(),
                    providers.join(",")
                ),
            ),
            claim_count: claims.len(),
            providers,
            results,
            consensus,
            created_at,
        };
        self.store().upsert(std::slice::from_ref(&run))?;
        if let Some(path) = out {
            storage::atomic(
                &self.workspace.join(path),
                &serde_json::to_vec_pretty(&run)?,
            )?
        }
        Ok(run)
    }
}
