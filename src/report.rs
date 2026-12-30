//! Read-only, report-local retrieval. A header is a search hint, never a substitute for a citation.
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportPassage {
    pub id: String,
    pub text: String,
    pub header: Option<String>,
}

pub struct ReportIndex {
    ids: Vec<String>,
    table: Vec<bool>,
    original: PassageIndex,
    body: PassageIndex,
    context: PassageIndex,
}

fn keywords(text: &str) -> String {
    tokens(text)
        .into_iter()
        .filter(|t| {
            !matches!(
                t.as_str(),
                "what"
                    | "is"
                    | "of"
                    | "the"
                    | "in"
                    | "to"
                    | "a"
                    | "an"
                    | "was"
                    | "for"
                    | "on"
                    | "and"
                    | "by"
                    | "how"
                    | "much"
                    | "did"
                    | "were"
                    | "are"
                    | "as"
                    | "at"
                    | "from"
                    | "between"
                    | "that"
                    | "with"
                    | "does"
                    | "it"
                    | "has"
                    | "be"
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl ReportIndex {
    pub fn new(rows: &[ReportPassage]) -> Result<Self> {
        let mut seen = HashSet::new();
        let mut body = Vec::new();
        let mut context = Vec::new();
        let mut original = Vec::new();
        for row in rows {
            ensure!(
                !row.id.trim().is_empty() && seen.insert(row.id.as_str()),
                "Missing or duplicate report passage ID"
            );
            let text = keywords(&row.text);
            let header = row.header.as_deref().map(keywords).unwrap_or_default();
            original.push(match row.header.as_deref() {
                Some(h) if !h.is_empty() => format!("{h} {}", row.text),
                _ => row.text.clone(),
            });
            context.push(if text.is_empty() {
                String::new()
            } else {
                format!("{text} {header}")
            });
            body.push(text);
        }
        Ok(Self {
            ids: rows.iter().map(|r| r.id.clone()).collect(),
            table: rows.iter().map(|r| r.header.is_some()).collect(),
            original: PassageIndex::new(&original),
            body: PassageIndex::new(&body),
            context: PassageIndex::new(&context),
        })
    }

    /// Return source IDs, in order, for inspection. Does not verify or generate claims.
    pub fn search(&self, query: &str, k: usize) -> Vec<&str> {
        if !self.table.contains(&true) {
            return self
                .original
                .search(query, &[], k)
                .into_iter()
                .map(|(id, _)| self.ids[id].as_str())
                .collect();
        }
        let q = keywords(query);
        if q.is_empty() || k == 0 {
            return vec![];
        }
        let depth = k.saturating_mul(4).min(self.ids.len());
        let mut scores = BTreeMap::new();
        let mut row_matches = HashSet::new();
        // Blend two views so a common year in a heading cannot swamp narrative matches.
        for (index, weight, body) in [(&self.context, 1., false), (&self.body, 0.6, true)] {
            for (rank, (id, _)) in index.search(&q, &[], depth).into_iter().enumerate() {
                if body && self.table[id] {
                    row_matches.insert(id);
                }
                *scores.entry(id).or_insert(0.0_f64) += weight / (4. + rank as f64);
            }
        }
        if row_matches.is_empty() {
            let prior = self.original.search(query, &[], k);
            if prior.len() == k && prior.iter().all(|(id, _)| !self.table[*id]) {
                return prior
                    .into_iter()
                    .map(|(id, _)| self.ids[id].as_str())
                    .collect();
            }
        }
        let mut hits: Vec<_> = scores.into_iter().collect();
        hits.sort_by(|a, b| b.1.total_cmp(&a.1));
        // Avoid crowding out the narrative with repeated column headings.
        if k >= 3
            && hits.len() > k
            && hits[..k].iter().all(|r| self.table[r.0])
            && let Some(pos) = hits.iter().position(|r| !self.table[r.0])
        {
            hits.swap(k - 1, pos);
        } else if k >= 3
            && hits.len() > k
            && hits[..k].iter().all(|r| !self.table[r.0])
            && let Some(pos) = hits.iter().position(|r| row_matches.contains(&r.0))
        {
            hits.swap(k - 1, pos);
        }
        hits.into_iter()
            .take(k)
            .map(|(i, _)| self.ids[i].as_str())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, text: &str, header: Option<&str>) -> ReportPassage {
        ReportPassage {
            id: id.into(),
            text: text.into(),
            header: header.map(String::from),
        }
    }

    #[test]
    fn no_header_only_citations_for_blank_rows_or_unmatched_queries() {
        let index = ReportIndex::new(&[
            row("1", "", Some("North")),
            row("2", "South 40", Some("Revenue")),
            row("3", "East 20", Some("Units")),
        ])
        .unwrap();
        assert_eq!(index.search("revenue", 5), ["2"]);
        for q in ["unrelated", "North", ""] {
            assert!(index.search(q, 5).is_empty());
        }
        assert!(index.search("South", 0).is_empty());
    }

    #[test]
    fn report_ids_must_be_unambiguous() {
        assert!(ReportIndex::new(&[row("a", "one", None), row("a", "two", Some("year"))]).is_err());
        assert!(ReportIndex::new(&[row(" ", "one", None)]).is_err());
    }

    #[test]
    fn preserves_narrative_and_returns_distinct_evidence() {
        let index = ReportIndex::new(&[
            row("n1", "asset reductions", None),
            row("n2", "asset notes", None),
            row("west", "west", Some("Revenue")),
            row("east", "east", Some("Revenue")),
            row("north", "north", Some("Revenue")),
            row("note", "Revenue details in notes", None),
        ])
        .unwrap();
        assert_eq!(index.search("asset", 2), ["n1", "n2"]);
        let results = index.search("revenue", 3);
        assert!(results.contains(&"note"));
        assert_eq!(results.iter().collect::<HashSet<_>>().len(), 3);
    }
}
