//! Extract on original Unicode windows. Scope model-local identifiers and
//! merge duplicates from overlapping windows before applying governance.
use super::*;

fn windows(text: &str) -> Vec<&str> {
    const SIZE: usize = 15000;
    let mut rest = text;
    let mut parts = vec![];
    while let Some((end, _)) = rest.char_indices().nth(SIZE) {
        let cut = rest[..end]
            .rfind(['\n', '。', '!', '?', '.'])
            .filter(|i| *i > end / 2);
        if let Some(i) = cut {
            let end = i + rest[i..].chars().next().unwrap().len_utf8();
            parts.push(&rest[..end]);
            rest = &rest[end..];
        } else {
            parts.push(&rest[..end]);
            let from = rest[..end].char_indices().rev().nth(255).unwrap().0;
            rest = &rest[from..];
        }
    }
    if !rest.trim().is_empty() {
        parts.push(rest);
    }
    parts
}
fn merge(a: &mut Vec<String>, b: Vec<String>) {
    for id in b {
        if !a.contains(&id) {
            a.push(id)
        }
    }
}
fn refs(ids: &mut [String], map: &HashMap<String, String>) {
    for id in ids {
        if let Some(new) = map.get(id) {
            id.clone_from(new)
        }
    }
}
fn entity(id: &mut String, map: &HashMap<String, String>) {
    if let Some(new) = map.get(id) {
        id.clone_from(new)
    }
}
pub fn extract(doc: &Document, llm: &dyn LanguageModel) -> Result<(WikiPage, Knowledge)> {
    let parts = windows(&doc.content);
    let multi = parts.len() > 1;
    let mut wiki: Option<WikiPage> = None;
    let mut claims = IndexMap::<String, Claim>::new();
    let mut evidence = IndexMap::<String, Evidence>::new();
    let mut entities = IndexMap::<String, Entity>::new();
    let mut relations = IndexMap::<String, Relation>::new();
    for text in parts {
        let window;
        let d = if multi {
            window = Document {
                id: doc.id.clone(),
                title: doc.title.clone(),
                source_path: doc.source_path.clone(),
                source_type: doc.source_type.clone(),
                content: text.to_owned(),
                author: doc.author.clone(),
                created_at: doc.created_at,
                ingested_at: doc.ingested_at,
                hash: doc.hash.clone(),
                metadata: doc
                    .metadata
                    .iter()
                    .filter(|(k, _)| !matches!(k.as_str(), "table_cells" | "ocr_regions"))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
            };
            &window
        } else {
            doc
        };
        let page = llm.generate_wiki_page(d)?;
        let k = llm.extract_knowledge(d, &page)?;
        if let Some(ref mut w) = wiki {
            w.content_md.push_str("\n\n");
            w.content_md.push_str(&page.content_md);
            merge(&mut w.wikilinks, page.wikilinks);
        } else {
            wiki = Some(page);
        }
        let mut ev_map = HashMap::new();
        let mut claim_map = HashMap::new();
        let mut entity_map = HashMap::new();
        for mut e in k.evidence {
            if multi {
                let id = stable_id("ev", &format!("{}:{}", doc.id, e.quote));
                ev_map.insert(e.id, id.clone());
                e.id = id;
            }
            if !text.contains(&e.quote) || !layout::bind(&mut e, doc) {
                e.governance.review_state = "pending_review".into();
                e.governance.governance_notes =
                    Some("Quote is missing, ambiguous or outside the source window.".into());
            }
            evidence.entry(e.id.clone()).or_insert(e);
        }
        for mut c in k.claims {
            if multi {
                let id = stable_id("claim", &format!("{}:{}", doc.id, c.text));
                claim_map.insert(c.id, id.clone());
                c.id = id;
                refs(&mut c.evidence_ids, &ev_map);
            }
            if let Some(existing) = claims.get_mut(&c.id) {
                merge(&mut existing.evidence_ids, c.evidence_ids);
            } else {
                claims.insert(c.id.clone(), c);
            }
        }
        for mut e in k.entities {
            if multi {
                let id = stable_id("entity", &e.name.to_lowercase());
                entity_map.insert(e.id, id.clone());
                e.id = id;
            }
            entities.entry(e.id.clone()).or_insert(e);
        }
        for mut r in k.relations {
            if multi {
                entity(&mut r.subject_id, &entity_map);
                entity(&mut r.object_id, &entity_map);
                r.id = stable_id(
                    "rel",
                    &format!("{}:{}:{}", r.subject_id, r.predicate, r.object_id),
                );
                refs(&mut r.evidence_ids, &ev_map);
                refs(&mut r.claim_ids, &claim_map);
            }
            if let Some(existing) = relations.get_mut(&r.id) {
                merge(&mut existing.evidence_ids, r.evidence_ids);
                merge(&mut existing.claim_ids, r.claim_ids);
            } else {
                relations.insert(r.id.clone(), r);
            }
        }
    }
    Ok((
        wiki.context("Empty source")?,
        Knowledge {
            claims: claims.into_values().collect(),
            entities: entities.into_values().collect(),
            evidence: evidence.into_values().collect(),
            relations: relations.into_values().collect(),
        },
    ))
}
