use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize, de::Error};
use serde_json::Value;

fn confidence<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    let n = f64::deserialize(d)?;
    if (0.0..=1.0).contains(&n) {
        Ok(n)
    } else {
        Err(D::Error::custom("confidence must be between 0 and 1"))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GovernanceFields {
    #[serde(
        deserialize_with = "parse_governancefields_review_state",
        default = "default_governancefields_review_state"
    )]
    pub review_state: String,
    #[serde(default = "default_governancefields_version")]
    pub version: usize,
    #[serde(default = "default_governancefields_created_by")]
    pub created_by: String,
    #[serde(default = "default_governancefields_updated_by")]
    pub updated_by: String,
    #[serde(default = "Utc::now")]
    pub updated_at: DateTime<Utc>,
    #[serde(default)]
    pub supersedes_id: Option<String>,
    #[serde(default)]
    pub superseded_by_id: Option<String>,
    #[serde(default)]
    pub governance_notes: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Document {
    pub id: String,
    pub title: String,
    pub source_path: String,
    #[serde(deserialize_with = "parse_document_source_type")]
    pub source_type: String,
    pub content: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub created_at: Option<DateTime<Utc>>,
    #[serde(default = "Utc::now")]
    pub ingested_at: DateTime<Utc>,
    pub hash: String,
    #[serde(default)]
    pub metadata: serde_json::Map<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WikiPage {
    #[serde(flatten)]
    pub governance: GovernanceFields,
    pub id: String,
    pub title: String,
    #[serde(deserialize_with = "parse_wikipage_page_type")]
    pub page_type: String,
    pub path: String,
    pub content_md: String,
    #[serde(default)]
    pub source_ids: Vec<String>,
    #[serde(default)]
    pub wikilinks: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TextUnit {
    pub id: String,
    pub document_id: String,
    pub text: String,
    pub chunk_index: usize,
    pub start_char: usize,
    pub end_char: usize,
    pub token_count: usize,
    #[serde(default)]
    pub source_ids: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Evidence {
    #[serde(flatten)]
    pub governance: GovernanceFields,
    pub id: String,
    pub source_id: String,
    pub quote: String,
    #[serde(default)]
    pub page_number: Option<usize>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub section: Option<String>,
    #[serde(
        deserialize_with = "parse_evidence_source_mode",
        default = "default_evidence_source_mode"
    )]
    pub source_mode: String,
    #[serde(deserialize_with = "confidence")]
    pub confidence: f64,
    #[serde(default)]
    pub source_content_hash: Option<String>,
    #[serde(default)]
    pub quote_start: Option<usize>,
    #[serde(default)]
    pub quote_end: Option<usize>,
    #[serde(default)]
    pub observed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub extractor_version: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Claim {
    #[serde(flatten)]
    pub governance: GovernanceFields,
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub source_ids: Vec<String>,
    #[serde(default)]
    pub evidence_ids: Vec<String>,
    #[serde(default)]
    pub subject: Option<String>,
    #[serde(default)]
    pub predicate: Option<String>,
    #[serde(default)]
    pub object: Option<String>,
    #[serde(deserialize_with = "confidence")]
    pub confidence: f64,
    #[serde(
        deserialize_with = "parse_claim_status",
        default = "default_claim_status"
    )]
    pub status: String,
    #[serde(default = "Utc::now")]
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub observed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub valid_from: Option<DateTime<Utc>>,
    #[serde(default)]
    pub valid_to: Option<DateTime<Utc>>,
    #[serde(default)]
    pub conflicts_with: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entity {
    #[serde(flatten)]
    pub governance: GovernanceFields,
    pub id: String,
    pub name: String,
    pub entity_type: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub source_ids: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Relation {
    #[serde(flatten)]
    pub governance: GovernanceFields,
    pub id: String,
    pub subject_id: String,
    pub predicate: String,
    pub object_id: String,
    #[serde(default)]
    pub claim_ids: Vec<String>,
    #[serde(default)]
    pub evidence_ids: Vec<String>,
    #[serde(deserialize_with = "confidence")]
    pub confidence: f64,
    #[serde(default)]
    pub valid_from: Option<DateTime<Utc>>,
    #[serde(default)]
    pub valid_to: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EmbeddingRecord {
    pub id: String,
    #[serde(deserialize_with = "parse_embeddingrecord_record_type")]
    pub record_type: String,
    pub record_id: String,
    pub embedding: Vec<f64>,
    pub model: String,
    pub dimensions: usize,
    pub text: String,
    #[serde(default = "Utc::now")]
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuditEvent {
    pub id: String,
    #[serde(deserialize_with = "parse_auditevent_event_type")]
    pub event_type: String,
    pub target_type: String,
    pub target_id: String,
    #[serde(default = "default_auditevent_actor")]
    pub actor: String,
    #[serde(default = "default_auditevent_source")]
    pub source: String,
    #[serde(default)]
    pub before: Option<serde_json::Map<String, Value>>,
    #[serde(default)]
    pub after: Option<serde_json::Map<String, Value>>,
    #[serde(default = "Utc::now")]
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VerificationIssue {
    pub code: String,
    pub message: String,
    #[serde(
        deserialize_with = "parse_verificationissue_severity",
        default = "default_verificationissue_severity"
    )]
    pub severity: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VerificationResult {
    pub target_type: String,
    pub target_id: String,
    pub valid: bool,
    #[serde(default)]
    pub review_state: Option<String>,
    #[serde(default)]
    pub confidence: Option<f64>,
    #[serde(default)]
    pub evidence: Vec<Evidence>,
    #[serde(default)]
    pub issues: Vec<VerificationIssue>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TraceNode {
    pub kind: String,
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub metadata: serde_json::Map<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TraceResult {
    pub target_type: String,
    pub target_id: String,
    #[serde(default)]
    pub nodes: Vec<TraceNode>,
    #[serde(default)]
    pub gaps: Vec<VerificationIssue>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UpdateProposalDraft {
    pub id: String,
    pub proposal_type: String,
    pub target_type: String,
    #[serde(default)]
    pub target_id: Option<String>,
    pub title: String,
    pub rationale: String,
    #[serde(default)]
    pub evidence_ids: Vec<String>,
    #[serde(default)]
    pub source_signal_ids: Vec<String>,
    #[serde(default)]
    pub proposed_change: serde_json::Map<String, Value>,
    #[serde(
        deserialize_with = "confidence",
        default = "default_updateproposaldraft_confidence"
    )]
    pub confidence: f64,
    #[serde(default = "default_updateproposaldraft_status")]
    pub status: String,
    #[serde(default = "Utc::now")]
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OntologySchema {
    #[serde(default = "default_ontologyschema_id")]
    pub id: String,
    #[serde(default)]
    pub entity_types: Vec<String>,
    #[serde(default)]
    pub relation_predicates: Vec<String>,
    #[serde(default = "default_ontologyschema_require_claim_evidence")]
    pub require_claim_evidence: bool,
    #[serde(default = "default_ontologyschema_require_relation_trace")]
    pub require_relation_trace: bool,
    #[serde(default = "Utc::now")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ApplyResult {
    #[serde(deserialize_with = "parse_applyresult_status")]
    pub status: String,
    pub message: String,
    #[serde(default)]
    pub audit_event_ids: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LintIssue {
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(
        deserialize_with = "parse_lintissue_severity",
        default = "default_lintissue_severity"
    )]
    pub severity: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QueryHit {
    #[serde(deserialize_with = "parse_queryhit_kind")]
    pub kind: String,
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    pub text: String,
    pub score: f64,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub evidence_ids: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReasoningStep {
    pub id: String,
    pub order: usize,
    pub description: String,
    #[serde(default)]
    pub claim_ids: Vec<String>,
    #[serde(default)]
    pub relation_ids: Vec<String>,
    #[serde(default)]
    pub evidence_ids: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReasoningTrace {
    pub id: String,
    #[serde(default)]
    pub correlation_id: Option<String>,
    #[serde(default)]
    pub decision_id: Option<String>,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub step_id: Option<String>,
    #[serde(default)]
    pub import_request_id: Option<String>,
    #[serde(default)]
    pub input_claim_ids: Vec<String>,
    #[serde(default)]
    pub input_evidence_ids: Vec<String>,
    #[serde(default)]
    pub evidence_snapshot_hash: Option<String>,
    pub question: String,
    pub answer: String,
    #[serde(
        deserialize_with = "parse_reasoningtrace_mode",
        default = "default_reasoningtrace_mode"
    )]
    pub mode: String,
    #[serde(default)]
    pub hits: Vec<QueryHit>,
    #[serde(default)]
    pub used_claim_ids: Vec<String>,
    #[serde(default)]
    pub used_relation_ids: Vec<String>,
    #[serde(default)]
    pub used_evidence_ids: Vec<String>,
    #[serde(default)]
    pub reasoning_steps: Vec<ReasoningStep>,
    #[serde(
        deserialize_with = "confidence",
        default = "default_reasoningtrace_confidence"
    )]
    pub confidence: f64,
    #[serde(default)]
    pub decision_output: Option<String>,
    #[serde(default = "Utc::now")]
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QueryResult {
    pub question: String,
    #[serde(
        deserialize_with = "parse_queryresult_mode",
        default = "default_queryresult_mode"
    )]
    pub mode: String,
    pub answer: String,
    pub hits: Vec<QueryHit>,
    #[serde(default)]
    pub evidence: Vec<Evidence>,
    #[serde(default)]
    pub trace_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ContextFact {
    pub id: String,
    pub key: String,
    pub value: Value,
    pub source_id: String,
    pub source_content_hash: String,
    pub source_version: usize,
    pub evidence_ids: Vec<String>,
    pub observed_at: DateTime<Utc>,
    #[serde(default)]
    pub valid_from: Option<DateTime<Utc>>,
    #[serde(default)]
    pub valid_to: Option<DateTime<Utc>>,
    #[serde(default)]
    pub conflicts_with: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ContextBundle {
    #[serde(
        deserialize_with = "parse_contextbundle_contract_version",
        default = "default_contextbundle_contract_version"
    )]
    pub contract_version: String,
    #[serde(
        deserialize_with = "parse_contextbundle_capability_role",
        default = "default_contextbundle_capability_role"
    )]
    pub capability_role: String,
    pub query: String,
    #[serde(default = "Utc::now")]
    pub captured_at: DateTime<Utc>,
    #[serde(default)]
    pub facts: Vec<ContextFact>,
    #[serde(default)]
    pub unknowns: Vec<String>,
    #[serde(default)]
    pub generated_answer: (),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CrossValidationClaimResult {
    pub claim_id: String,
    pub supported: bool,
    #[serde(deserialize_with = "parse_crossvalidationclaimresult_support_level")]
    pub support_level: String,
    pub citation_ok: bool,
    pub planning_fact_ok: bool,
    #[serde(default)]
    pub issues: Vec<String>,
    pub rationale: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CrossValidationProviderResult {
    #[serde(default = "default_crossvalidationproviderresult_contract_version")]
    pub contract_version: String,
    #[serde(
        deserialize_with = "parse_crossvalidationproviderresult_authority",
        default = "default_crossvalidationproviderresult_authority"
    )]
    pub authority: String,
    pub provider: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default = "default_crossvalidationproviderresult_prompt_version")]
    pub prompt_version: String,
    #[serde(default)]
    pub usage: Option<serde_json::Map<String, Value>>,
    #[serde(
        deserialize_with = "parse_crossvalidationproviderresult_status",
        default = "default_crossvalidationproviderresult_status"
    )]
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub items: Vec<CrossValidationClaimResult>,
    #[serde(default)]
    pub summary: serde_json::Map<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CrossValidationConsensus {
    #[serde(
        deserialize_with = "parse_crossvalidationconsensus_authority",
        default = "default_crossvalidationconsensus_authority"
    )]
    pub authority: String,
    pub claim_id: String,
    #[serde(deserialize_with = "parse_crossvalidationconsensus_verdict")]
    pub verdict: String,
    #[serde(default)]
    pub validators: Vec<String>,
    #[serde(default)]
    pub supported_by: Vec<String>,
    #[serde(default)]
    pub flagged_by: Vec<String>,
    #[serde(default)]
    pub issues: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CrossValidationRun {
    pub id: String,
    pub providers: Vec<String>,
    pub claim_count: usize,
    #[serde(default)]
    pub results: Vec<CrossValidationProviderResult>,
    #[serde(default)]
    pub consensus: Vec<CrossValidationConsensus>,
    #[serde(default = "Utc::now")]
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IngestResult {
    #[serde(
        deserialize_with = "parse_ingestresult_ingest_status",
        default = "default_ingestresult_ingest_status"
    )]
    pub ingest_status: String,
    #[serde(default)]
    pub source_format: Option<String>,
    #[serde(default)]
    pub request_id: Option<String>,
    pub document: Document,
    #[serde(default)]
    pub text_units: Vec<TextUnit>,
    pub wiki_page: WikiPage,
    #[serde(default)]
    pub wiki_pages: Vec<WikiPage>,
    #[serde(default)]
    pub claims: Vec<Claim>,
    #[serde(default)]
    pub evidence: Vec<Evidence>,
    #[serde(default)]
    pub entities: Vec<Entity>,
    #[serde(default)]
    pub relations: Vec<Relation>,
    #[serde(default)]
    pub proposals: Vec<UpdateProposalDraft>,
}

macro_rules! validate_string {
    ($name:ident, $($allowed:literal),+) => {
        fn $name<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
            let s = String::deserialize(d)?;
            match s.as_str() {
                $($allowed)|+ => Ok(s),
                _ => Err(D::Error::unknown_variant(&s, &[$($allowed),+])),
            }
        }
    };
}
validate_string!(
    parse_governancefields_review_state,
    "auto_accepted",
    "pending_review",
    "approved",
    "rejected",
    "superseded"
);
validate_string!(parse_document_source_type, "txt", "md", "docx", "pdf");
validate_string!(
    parse_wikipage_page_type,
    "source",
    "entity",
    "concept",
    "synthesis",
    "comparison"
);
validate_string!(
    parse_evidence_source_mode,
    "native_text",
    "ocr_text",
    "timeout_placeholder",
    "failed_placeholder",
    "unknown"
);
validate_string!(
    parse_claim_status,
    "active",
    "uncertain",
    "contradicted",
    "outdated"
);
validate_string!(
    parse_embeddingrecord_record_type,
    "text_unit",
    "wiki_page",
    "claim",
    "evidence",
    "entity",
    "relation"
);
validate_string!(
    parse_auditevent_event_type,
    "create",
    "update",
    "delete",
    "proposal",
    "export",
    "apply"
);
validate_string!(parse_verificationissue_severity, "info", "warning", "error");
validate_string!(parse_applyresult_status, "applied", "rejected");
validate_string!(parse_lintissue_severity, "info", "warning", "error");
validate_string!(
    parse_queryhit_kind,
    "wiki",
    "claim",
    "evidence",
    "text_unit",
    "entity",
    "relation"
);
validate_string!(parse_reasoningtrace_mode, "basic", "local");
validate_string!(parse_queryresult_mode, "basic", "local");
validate_string!(parse_contextbundle_contract_version, "context-bundle/2.0");
validate_string!(parse_contextbundle_capability_role, "context_provider");
validate_string!(
    parse_crossvalidationclaimresult_support_level,
    "full",
    "partial",
    "unsupported",
    "unclear"
);
validate_string!(parse_crossvalidationproviderresult_authority, "advisory");
validate_string!(parse_crossvalidationproviderresult_status, "ok", "error");
validate_string!(
    parse_crossvalidationconsensus_authority,
    "advisory_model_consensus"
);
validate_string!(
    parse_crossvalidationconsensus_verdict,
    "accepted",
    "needs_review",
    "rejected",
    "error"
);
validate_string!(parse_ingestresult_ingest_status, "ingested", "empty_import");
fn default_governancefields_review_state() -> String {
    "auto_accepted".into()
}

fn default_governancefields_version() -> usize {
    1
}

fn default_governancefields_created_by() -> String {
    "system".into()
}

fn default_governancefields_updated_by() -> String {
    "system".into()
}

fn default_evidence_source_mode() -> String {
    "unknown".into()
}

fn default_claim_status() -> String {
    "active".into()
}

fn default_auditevent_actor() -> String {
    "system".into()
}

fn default_auditevent_source() -> String {
    "llm-kg".into()
}

fn default_verificationissue_severity() -> String {
    "warning".into()
}

fn default_updateproposaldraft_confidence() -> f64 {
    0.5
}

fn default_updateproposaldraft_status() -> String {
    "draft".into()
}

fn default_ontologyschema_id() -> String {
    "generic".into()
}

fn default_ontologyschema_require_claim_evidence() -> bool {
    true
}

fn default_ontologyschema_require_relation_trace() -> bool {
    true
}

fn default_lintissue_severity() -> String {
    "warning".into()
}

fn default_reasoningtrace_mode() -> String {
    "local".into()
}

fn default_reasoningtrace_confidence() -> f64 {
    0.5
}

fn default_queryresult_mode() -> String {
    "local".into()
}

fn default_contextbundle_contract_version() -> String {
    "context-bundle/2.0".into()
}

fn default_contextbundle_capability_role() -> String {
    "context_provider".into()
}

fn default_crossvalidationproviderresult_contract_version() -> String {
    "model-review/2.0".into()
}

fn default_crossvalidationproviderresult_authority() -> String {
    "advisory".into()
}

fn default_crossvalidationproviderresult_prompt_version() -> String {
    "claim-support-review/2".into()
}

fn default_crossvalidationproviderresult_status() -> String {
    "ok".into()
}

fn default_crossvalidationconsensus_authority() -> String {
    "advisory_model_consensus".into()
}

fn default_ingestresult_ingest_status() -> String {
    "ingested".into()
}
