use super::*;

#[derive(Debug, Clone, Serialize)]
pub struct OntologyIssue {
    pub code: &'static str,
    pub target_type: &'static str,
    pub target_id: String,
    pub message: String,
}

impl OntologySchema {
    pub fn validate_entity(&self, entity: &Entity) -> Vec<OntologyIssue> {
        if self
            .entity_types
            .iter()
            .any(|t| t.eq_ignore_ascii_case(&entity.entity_type))
        {
            return vec![];
        }
        vec![OntologyIssue {
            code: "unknown_entity_type",
            target_type: "entity",
            target_id: entity.id.clone(),
            message: format!("Unknown entity type: {}", entity.entity_type),
        }]
    }

    pub fn validate_relation(&self, r: &Relation, entities: &HashSet<&str>) -> Vec<OntologyIssue> {
        let mut issues = vec![];
        let mut push = |code, message| {
            issues.push(OntologyIssue {
                code,
                target_type: "relation",
                target_id: r.id.clone(),
                message,
            })
        };
        if !self
            .relation_predicates
            .iter()
            .any(|p| p.eq_ignore_ascii_case(&r.predicate))
        {
            push(
                "unknown_relation_predicate",
                format!("Unknown relation predicate: {}", r.predicate),
            );
        }
        if !entities.contains(r.subject_id.as_str()) {
            push(
                "relation_missing_subject",
                format!("Relation subject does not exist: {}", r.subject_id),
            );
        }
        if !entities.contains(r.object_id.as_str()) {
            push(
                "relation_missing_object",
                format!("Relation object does not exist: {}", r.object_id),
            );
        }
        issues
    }
}
