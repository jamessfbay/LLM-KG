use super::*;
pub(crate) fn title_case(s: &str) -> String {
    let mut first = true;
    s.chars()
        .map(|c| {
            let ch = if first {
                c.to_ascii_uppercase()
            } else {
                c.to_ascii_lowercase()
            };
            first = !c.is_alphabetic();
            ch
        })
        .collect()
}

fn claim_line(c: &Claim) -> String {
    format!("- {} (`{}`)", c.text, c.evidence_ids.join(", "))
}

fn related(c: &Claim, e: &Entity) -> bool {
    c.subject.as_ref() == Some(&e.name) || c.object.as_ref() == Some(&e.name)
}

pub fn compile(source: &WikiPage, k: &Knowledge) -> Result<Vec<WikiPage>> {
    let mut pages = vec![source.clone()];
    let mut groups: BTreeMap<&str, Vec<&Entity>> = BTreeMap::new();
    for e in &k.entities {
        groups.entry(&e.entity_type).or_default().push(e);
        let mut lines = vec![
            format!(
                "# {}\n\n## Type\n{}\n\n## Description",
                e.name, e.entity_type
            ),
            e.description.clone().unwrap_or_else(|| {
                format!("{} is an entity extracted from source material.", e.name)
            }),
            "\n## Source IDs".into(),
        ];
        lines.extend(e.source_ids.iter().map(|id| format!("- `{id}`")));
        pages.push(from_value(json!({
            "id": stable_id("wiki",&format!("entity:{}",e.id)),
            "page_type": "entity",
            "path": format!("wiki/entities/{}.md",slug(&e.name)),
            "title": e.name,
            "content_md": lines.join("\n")+"\n",
            "source_ids": e.source_ids,
            "tags": [e.entity_type]
        }))?);
    }
    let mut add = |kind: &str,
                   tag: &str,
                   title: String,
                   items: Vec<&Entity>,
                   lines: Vec<String>|
     -> Result<()> {
        let concept = kind == "concept";
        let key = if concept {
            format!("concept:{}:{tag}", source.id)
        } else {
            format!("{kind}:{}", source.id)
        };
        let id = stable_id("wiki", &key);
        let dir = if kind == "synthesis" {
            kind.into()
        } else {
            format!("{kind}s")
        };
        let path = format!(
            "wiki/{dir}/{}-{}.md",
            slug(if concept { tag } else { &source.title }),
            &id[id.len() - 8..]
        );
        let names: Vec<_> = items.iter().map(|e| &e.name).collect();
        pages.push(from_value(json!({
            "id": id,
            "page_type": kind,
            "title": title,
            "path": path,
            "content_md": lines.join("\n")+"\n",
            "source_ids": source.source_ids,
            "wikilinks": names,
            "tags": [tag]
        }))?);
        Ok(())
    };
    for (&ty, items) in &groups {
        if matches!(ty, "person" | "project" | "organization" | "document") {
            continue;
        }
        let title = format!("{} Concepts", title_case(ty));
        let mut lines = vec![format!("# {title}\n\n## Entities")];
        let mut sorted = items.clone();
        sorted.sort_by_key(|e| e.name.to_lowercase());
        lines.extend(sorted.iter().take(30).map(|e| format!("- [[{}]]", e.name)));
        lines.push("\n## Evidence-backed Claims".into());
        lines.extend(
            k.claims
                .iter()
                .filter(|c| items.iter().any(|e| related(c, e)))
                .take(10)
                .map(claim_line),
        );
        add("concept", ty, title, items.clone(), lines)?;
    }
    if !k.claims.is_empty() || !k.relations.is_empty() {
        let title = format!("Synthesis: {}", source.title);
        let mut lines = vec![format!("# {title}\n\n## Structure")];
        lines.extend(groups.iter().map(|(t, v)| format!("- {t}: {}", v.len())));
        lines.push("\n## Key Claims".into());
        lines.extend(k.claims.iter().take(12).map(claim_line));
        lines.push("\n## Relation Paths".into());
        lines.extend(k.relations.iter().take(12).map(|r| {
            format!(
                "- `{}` -> `{}` -> `{}`",
                r.subject_id, r.predicate, r.object_id
            )
        }));
        add(
            "synthesis",
            "synthesis",
            title,
            k.entities.iter().take(20).collect(),
            lines,
        )?;
    }
    let comparable: Vec<_> = k
        .entities
        .iter()
        .filter(|e| {
            matches!(
                e.entity_type.as_str(),
                "project" | "policy" | "organization" | "document"
            )
        })
        .take(12)
        .collect();
    if comparable.len() > 1 {
        let title = format!("Comparison: {}", source.title);
        let mut lines = vec![format!(
            "# {title}\n\n| Entity | Type | Evidence-backed Claims |\n| --- | --- | --- |"
        )];
        lines.extend(comparable.iter().map(|e| {
            format!(
                "| [[{}]] | {} | {} |",
                e.name,
                e.entity_type,
                k.claims.iter().filter(|c| related(c, e)).count()
            )
        }));
        add("comparison", "comparison", title, comparable, lines)?;
    }
    Ok(pages)
}
