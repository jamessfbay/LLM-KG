use super::*;
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Knowledge {
    pub claims: Vec<Claim>,
    pub evidence: Vec<Evidence>,
    pub entities: Vec<Entity>,
    pub relations: Vec<Relation>,
}

pub trait LanguageModel {
    fn generate_wiki_page(&self, doc: &Document) -> Result<WikiPage>;
    fn extract_knowledge(&self, doc: &Document, page: &WikiPage) -> Result<Knowledge>;
    fn answer_question(&self, question: &str, context: &str, mode: &str) -> Result<String>;
}

pub struct Mock;

fn sentences(content: &str) -> Vec<String> {
    static MARKER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\[Page\s+\d+\s+\|\s+[^\]]+\]").unwrap());
    let normalized = MARKER.replace_all(content, "\n");
    let mut parts = vec![];
    let mut start = 0;
    for (i, c) in normalized.char_indices() {
        let end = i + c.len_utf8();
        if end == normalized.len()
            || "。！？\n".contains(c)
            || (".!?".contains(c) && normalized[end..].starts_with(' '))
        {
            let s = normalized[start..end].trim();
            if s.chars().count() > 12 || (!s.is_ascii() && s.chars().count() > 2) {
                parts.push(s.to_owned())
            }
            start = end;
        }
    }
    parts
}

fn names(content: &str) -> Vec<String> {
    static NAME: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b[A-Z][A-Za-z0-9]*(?:\s+[A-Z][A-Za-z0-9]*){0,4}\b").unwrap()
    });
    NAME.find_iter(content)
        .map(|m| m.as_str())
        .filter(|&s| {
            !matches!(
                s,
                "The" | "This" | "That" | "These" | "Those" | "A" | "An" | "I"
            )
        })
        .map(str::to_string)
        .collect()
}

fn parts(s: &str) -> Option<[String; 3]> {
    static PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
        [
            "affects|supports|opposes|constrains|enables|mentions|updates",
            "is|are|was|were",
            "requires|required|limits|limited",
        ]
        .iter()
        .map(|p| Regex::new(&format!(r"(?i)^(.+?)\s+({p})\s+(.+)")).unwrap())
        .collect()
    });
    let clean = |v: &str| {
        v.trim_matches(|c: char| !c.is_ascii_alphanumeric())
            .split_whitespace()
            .take(6)
            .collect::<Vec<_>>()
            .join(" ")
    };
    for (i, re) in PATTERNS.iter().enumerate() {
        if let Some(m) = re.captures(s) {
            let (a, b) = (clean(&m[1]), clean(&m[3]));
            if !a.is_empty() && !b.is_empty() {
                return Some([
                    a,
                    if i == 1 {
                        "is".into()
                    } else {
                        m[2].to_lowercase()
                    },
                    b,
                ]);
            }
        }
    }
    let ns = names(s);
    (ns.len() >= 2).then(|| [ns[0].clone(), "mentions".into(), ns[1].clone()])
}

fn entity_type(name: &str) -> &'static str {
    let s = name.to_lowercase();
    let has = |list: &[&str]| list.iter().any(|v| s.contains(v));
    if has(&["policy", "law", "act", "sb ", "ab "]) {
        "policy"
    } else if has(&["city", "county", "department"]) {
        "jurisdiction"
    } else if has(&["project", "development"]) {
        "project"
    } else if has(&["risk", "issue"]) {
        "risk"
    } else {
        "concept"
    }
}
pub(crate) fn coverage(doc: &Document, indent: &str) -> String {
    let Some(c) = doc.metadata.get("pdf_page_coverage") else {
        return String::new();
    };
    [
        "total_pages",
        "native_pages",
        "ocr_pages",
        "timeout_pages",
        "failed_pages",
    ]
    .map(|k| format!("{indent}- {k}: `{}`", c[k].as_u64().unwrap_or(0)))
    .join("\n")
}

impl LanguageModel for Mock {
    fn generate_wiki_page(&self, d: &Document) -> Result<WikiPage> {
        let sentences = sentences(&d.content);
        let links: BTreeSet<_> = names(&d.content).into_iter().take(8).collect();
        let mut lines = vec![
            format!("# {}\n\n## Metadata", d.title),
            format!(
                "- source_id: `{}`\n- source_path: `{}`\n- source_type: `{}`\n- hash: `{}`",
                d.id, d.source_path, d.source_type, d.hash
            ),
        ];
        let coverage = coverage(d, "  ");
        if !coverage.is_empty() {
            lines.push(format!("- extraction_coverage:\n{coverage}"))
        }
        lines.push("\n## Summary".into());
        lines.push(if sentences.is_empty() {
            "No summary available.".into()
        } else {
            sentences[..sentences.len().min(3)].join(" ")
        });
        lines.push("\n## Key Claims".into());
        if sentences.is_empty() {
            lines.push("- No key points extracted.".into())
        }
        lines.extend(sentences.iter().take(5).map(|s| format!("- {s}")));
        lines.push("\n## Related Entities".into());
        lines.push(if links.is_empty() {
            "None".into()
        } else {
            links
                .iter()
                .map(|s| format!("[[{s}]]"))
                .collect::<Vec<_>>()
                .join(", ")
        });
        lines.push(String::new());
        let path = format!(
            "wiki/sources/{}-{}.md",
            slug(&d.title),
            d.id.chars()
                .skip(d.id.chars().count().saturating_sub(8))
                .collect::<String>()
        );
        Ok(from_value(json!({
            "id": stable_id("wiki",&format!("{}:source",d.id)),
            "title": d.title,
            "path": path,
            "page_type": "source",
            "content_md": lines.join("\n"),
            "source_ids": [d.id],
            "wikilinks": links,
            "tags": [d.source_type]
        }))?)
    }

    fn extract_knowledge(&self, d: &Document, page: &WikiPage) -> Result<Knowledge> {
        let mut k = Knowledge::default();
        let markers = Regex::new(r"\[Page\s+(\d+)\s+\|\s+([a-z_]+)")?;
        let mut entities = IndexMap::new();
        let mut ns = names(&d.content);
        if ns.is_empty() {
            ns.push(d.title.clone())
        }
        let mut add = |name: &str, desc: Option<String>| -> Result<String> {
            let id = stable_id("entity", &name.to_lowercase());
            if !entities.contains_key(&id) {
                entities.insert(
                    id.clone(),
                    from_value(json!({
                        "id": id,
                        "name": name,
                        "entity_type": entity_type(name),
                        "description": desc,
                        "source_ids": [d.id]
                    }))?,
                );
            }
            Ok(id)
        };
        for name in ns.into_iter().collect::<BTreeSet<_>>().into_iter().take(20) {
            add(&name, Some(format!("Entity extracted from {}.", d.title)))?;
        }
        for s in sentences(&d.content) {
            let marker = d
                .content
                .find(&s)
                .and_then(|pos| markers.captures_iter(&d.content[..pos]).last());
            let num = marker.as_ref().and_then(|m| m[1].parse::<usize>().ok());
            let mode = marker
                .as_ref()
                .map(|m| &m[2])
                .filter(|&m| {
                    matches!(
                        m,
                        "native_text" | "ocr_text" | "timeout_placeholder" | "failed_placeholder"
                    )
                })
                .unwrap_or("unknown");
            let key = format!("{}:{s}", d.id);
            let ev = stable_id("ev", &key);
            let claim = stable_id("claim", &key);
            k.evidence.push(from_value(json!({
                "id": ev,
                "source_id": d.id,
                "quote": truncate(&s,1000),
                "page_number": num,
                "section": page.title,
                "source_mode": mode,
                "confidence": 0.72
            }))?);
            let mut c: Claim = from_value(json!({
                "id": claim,
                "text": s,
                "source_ids": [d.id],
                "evidence_ids": [ev],
                "confidence": 0.68
            }))?;
            if let Some([a, p, b]) = parts(&s) {
                let subject = add(&a, None)?;
                let object = add(&b, None)?;
                k.relations.push(from_value(json!({
                    "id": stable_id("rel",&format!("{subject}:{p}:{object}")),
                    "subject_id": subject,
                    "object_id": object,
                    "predicate": p,
                    "claim_ids": [claim],
                    "evidence_ids": [ev],
                    "confidence": c.confidence
                }))?);
                c.subject = Some(a);
                c.object = Some(b);
                c.predicate = Some(p);
            }
            k.claims.push(c);
        }
        k.entities = entities.into_values().collect();
        Ok(k)
    }

    fn answer_question(&self, _: &str, context: &str, mode: &str) -> Result<String> {
        Ok(if context.trim().is_empty() {
            "No matching wiki pages, claims, or evidence were found.".into()
        } else {
            format!(
                "Mock {mode} answer based on retrieved evidence. Review the cited hits below; no unsupported reasoning was generated in mock mode."
            )
        })
    }
}
