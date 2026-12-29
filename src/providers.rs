use super::*;
use base64::Engine;
use reqwest::blocking::Client;
use std::{env, time::Duration};

pub struct OpenAi {
    settings: Settings,
    client: Client,
    base: String,
    key: String,
}

impl OpenAi {
    pub fn new(settings: Settings) -> Result<Self> {
        let key = env::var("OPENAI_API_KEY")
            .ok()
            .filter(|k| !k.is_empty())
            .context("OPENAI_API_KEY is not set")?;
        Ok(Self {
            settings,
            client: Client::new(),
            key,
            base: env::var("OPENAI_BASE_URL")
                .unwrap_or_else(|_| "https://api.openai.com/v1".into()),
        })
    }

    fn post(&self, path: &str, payload: Value, timeout: u64) -> Result<Value> {
        let response = self
            .client
            .post(format!("{}/{path}", self.base.trim_end_matches('/')))
            .bearer_auth(&self.key)
            .timeout(Duration::from_secs(timeout))
            .json(&payload)
            .send()?
            .error_for_status()?;
        Ok(response.json()?)
    }

    fn complete(&self, payload: Value, timeout: u64) -> Result<String> {
        let response = self.post("responses", payload, timeout)?;
        if let Some(s) = response["output_text"].as_str() {
            return Ok(s.into());
        }
        let mut text = String::new();
        for message in response["output"]
            .as_array()
            .context("Missing OpenAI response output")?
        {
            for part in message["content"].as_array().into_iter().flatten() {
                if part["type"] == "output_text" {
                    text.push_str(string(&part["text"]))
                }
            }
        }
        Ok(text)
    }
    pub(crate) fn ocr(&self, bytes: &[u8], page: u32) -> Result<String> {
        let image = base64::engine::general_purpose::STANDARD.encode(bytes);
        let prompt = format!(
            "Extract all visible text from this planning PDF page. Preserve useful labels, addresses, APNs, zoning references, sheet titles, dimensions, and notes. Return one JSON object with text (exact transcription) and regions (array of text, bbox [left,top,right,bottom] on a 0..1000 grid from top left, and optional 1-based row and column for cells). Each region text must occur in text. Do not infer invisible content.\n\nPDF page number: {page}"
        );
        self.complete(json!({
            "model": self.settings.ocr_model,
            "input": [{"role":"user","content":[{"type":"input_text","text":prompt},{"type":"input_image","image_url":format!("data:image/png;base64,{image}")}]}]
        }),self.settings.ocr_timeout_seconds)
    }

    fn structured(&self, d: &Document, page: &WikiPage) -> Result<Knowledge> {
        let s = &self.settings;
        let mut text = truncate(&d.content, 24000);
        if text.len() < d.content.len() {
            text.push_str("\n\n[Source text truncated for extraction input.]")
        }
        let prompt = format!(
            "{}\n\n{}\n\n{}\n\nReturn records that match the provided structured output schema. Every claim must reference existing evidence_ids. Every evidence record must quote source text exactly. Use page_number and source_mode when available from [Page N | mode] markers.\n\nDocument ID: {}\nSource path: {}\nPage coverage: {}\n\nPage-aware source text:\n{text}\n\nGenerated wiki context:\n{}",
            s.prompt("extract_claims")?,
            s.prompt("extract_entities")?,
            s.prompt("extract_relations")?,
            d.id,
            d.source_path,
            d.metadata.get("pdf_page_coverage").unwrap_or(&json!({})),
            truncate(&page.content_md, 6000)
        );
        let schema: Value = serde_json::from_str(include_str!("../config/extraction.json"))?;
        let response = self.complete(
            json!({
                "model": s.openai_model,
                "input": prompt,
                "text": {
                    "format": {
                        "type": "json_schema",
                        "name": "KnowledgeExtractionOutput",
                        "strict": true,
                        "schema": schema
                    }
                }
            }),
            600,
        )?;
        let mut parsed: Value = serde_json::from_str(&response)?;
        for (field, def) in [
            ("claims", "ExtractedClaim"),
            ("entities", "ExtractedEntity"),
            ("relations", "ExtractedRelation"),
            ("evidence", "ExtractedEvidence"),
        ] {
            let fields = &schema["$defs"][def];
            for item in parsed[field]
                .as_array_mut()
                .with_context(|| format!("Expected array: {field}"))?
            {
                let obj = item.as_object_mut().context("Expected record")?;
                ensure!(
                    obj.keys().all(|k| fields["properties"].get(k).is_some()),
                    "Unknown extraction field"
                );
                for name in strings(&fields["required"]) {
                    ensure!(obj.contains_key(&name), "Missing {def}.{name}")
                }
                if let Some(v) = obj.remove("rationale") {
                    ensure!(v.is_string(), "Invalid rationale");
                    obj.insert("governance_notes".into(), v);
                }
                if field == "evidence" {
                    ensure!(
                        matches!(
                            string(&item["source_mode"]),
                            "native_text" | "ocr_text" | "unknown"
                        ),
                        "Invalid source mode"
                    )
                }
            }
        }
        let mut k: Knowledge = from_value(parsed)?;
        k.evidence.retain(|e| !e.quote.trim().is_empty());
        k.claims.retain(|c| !c.text.trim().is_empty());
        k.entities.retain(|e| !e.name.trim().is_empty());
        k.relations.retain(|r| {
            !r.subject_id.is_empty() && !r.object_id.is_empty() && !r.predicate.is_empty()
        });
        for e in &mut k.evidence {
            if e.id.is_empty() {
                e.id = stable_id("ev", &format!("{}:{}", d.id, e.quote))
            }
            if e.source_id.is_empty() {
                e.source_id = d.id.clone()
            }
        }
        for c in &mut k.claims {
            if c.id.is_empty() {
                c.id = stable_id("claim", &format!("{}:{}", d.id, c.text))
            }
            if c.source_ids.is_empty() {
                c.source_ids.push(d.id.clone())
            }
        }
        for e in &mut k.entities {
            if e.id.is_empty() {
                e.id = stable_id("entity", &e.name.to_lowercase())
            }
            if e.source_ids.is_empty() {
                e.source_ids.push(d.id.clone())
            }
        }
        for r in &mut k.relations {
            if r.id.is_empty() {
                r.id = stable_id(
                    "rel",
                    &format!("{}:{}:{}", r.subject_id, r.predicate, r.object_id),
                )
            }
        }
        Ok(k)
    }
}

impl LanguageModel for OpenAi {
    fn generate_wiki_page(&self, d: &Document) -> Result<WikiPage> {
        let prompt = format!(
            "{}\n\nTitle: {}\nSource ID: {}\nContent:\n{}",
            self.settings.prompt("generate_wiki_page")?,
            d.title,
            d.id,
            truncate(&d.content, 16000)
        );
        let text = self.complete(
            json!({"model": self.settings.openai_model, "input": prompt}),
            600,
        )?;
        let mut page = Mock.generate_wiki_page(d)?;
        if !text.trim().is_empty() {
            let coverage = extraction::coverage(d, "");
            page.content_md = if coverage.is_empty() {
                text
            } else {
                format!("{}\n\n## Extraction Coverage\n{coverage}", text.trim_end())
            }
        }
        Ok(page)
    }

    fn extract_knowledge(&self, d: &Document, page: &WikiPage) -> Result<Knowledge> {
        match self.structured(d, page) {
            Err(_) if self.settings.llm_fallback_to_mock => Mock.extract_knowledge(d, page),
            result => result.context(concat!(
                "OpenAI structured extraction failed. ",
                "Set LLM_KG_OPENAI_FALLBACK_TO_MOCK=true to allow deterministic mock fallback."
            )),
        }
    }

    fn answer_question(&self, q: &str, context: &str, mode: &str) -> Result<String> {
        let prompt = format!(
            "{}\n\nQuestion: {q}\n\nContext:\n{}",
            self.settings.prompt(&format!("answer_{mode}"))?,
            truncate(context, 16000)
        );
        let text = self.complete(
            json!({"model": self.settings.openai_model, "input": prompt}),
            600,
        )?;
        if text.trim().is_empty() {
            Mock.answer_question(q, context, mode)
        } else {
            Ok(text.trim().into())
        }
    }
}

impl Settings {
    pub fn embed_texts(&self, texts: &[&str]) -> Result<Vec<Vec<f64>>> {
        if texts.is_empty() {
            return Ok(vec![]);
        }
        if texts.len() > 64 {
            let mut out = Vec::with_capacity(texts.len());
            for batch in texts.chunks(64) {
                out.extend(self.embed_texts(batch)?);
            }
            return Ok(out);
        }
        let dim = self.embedding_dimensions;
        ensure!(dim > 0, "Embedding dimensions must be positive");
        match self.embedding_provider.as_str() {
            "mock" => Ok(texts
                .iter()
                .map(|s| {
                    let mut v = vec![0_f64; dim];
                    for token in tokens(s) {
                        let hash = Sha256::digest(token);
                        let index =
                            u32::from_be_bytes(hash[..4].try_into().unwrap()) as usize % dim;
                        v[index] += if hash[4] % 2 == 0 { 1. } else { -1. };
                    }
                    let norm = v.iter().map(|x| x * x).sum::<f64>().sqrt();
                    if norm > 0. {
                        for x in &mut v {
                            *x /= norm
                        }
                    }
                    v
                })
                .collect()),
            "openai" => {
                let data = OpenAi::new(self.clone())?.post(
                    "embeddings",
                    json!({"model": self.embedding_model, "input": texts, "dimensions": dim}),
                    600,
                )?;
                let mut rows = data["data"]
                    .as_array()
                    .context("Missing embeddings")?
                    .clone();
                rows.sort_by_key(|v| v["index"].as_u64());
                let vectors: Vec<Vec<f64>> = rows
                    .into_iter()
                    .map(|v| from_value(v["embedding"].clone()))
                    .collect::<Result<_, _>>()?;
                ensure!(
                    vectors.len() == texts.len() && vectors.iter().all(|v| v.len() == dim),
                    "Unexpected embedding count or dimensions"
                );
                Ok(vectors)
            }
            p => bail!("Unsupported embedding provider: {p}"),
        }
    }

    pub fn embeddings(&self, r: &IngestResult) -> Result<Vec<EmbeddingRecord>> {
        let mut targets = vec![];
        for u in &r.text_units {
            targets.push(("text_unit", &u.id, u.text.clone()))
        }
        for p in &r.wiki_pages {
            targets.push(("wiki_page", &p.id, p.content_md.clone()))
        }
        for c in &r.claims {
            targets.push(("claim", &c.id, c.text.clone()))
        }
        for e in &r.evidence {
            targets.push(("evidence", &e.id, e.quote.clone()))
        }
        for e in &r.entities {
            targets.push((
                "entity",
                &e.id,
                format!(
                    "{}\n{}\n{}",
                    e.name,
                    e.entity_type,
                    e.description.as_deref().unwrap_or("")
                ),
            ))
        }
        let vectors =
            self.embed_texts(&targets.iter().map(|t| t.2.as_str()).collect::<Vec<_>>())?;
        Ok(targets
            .into_iter()
            .zip(vectors)
            .map(|((ty, id, text), embedding)| EmbeddingRecord {
                id: stable_id("emb", &format!("{ty}:{id}:{}", self.embedding_model)),
                record_id: id.clone(),
                record_type: ty.into(),
                text,
                embedding,
                model: self.embedding_model.clone(),
                dimensions: self.embedding_dimensions,
                created_at: Utc::now(),
            })
            .collect())
    }
}
