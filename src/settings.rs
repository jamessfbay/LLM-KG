use super::*;
use std::env;

#[derive(Clone)]
pub struct Settings {
    pub workspace: PathBuf,
    pub llm_provider: String,
    pub openai_model: String,
    pub llm_fallback_to_mock: bool,
    pub database_url: Option<String>,
    pub embedding_provider: String,
    pub embedding_model: String,
    pub embedding_dimensions: usize,
    pub top_k: usize,
    pub query_default_mode: String,
    pub ontology_profile: String,
    pub governance_enforce_evidence: bool,
    pub governance_enforce_relation_trace: bool,
    pub kee_workspace: Option<PathBuf>,
    pub kee_enable_direct_adapter: bool,
    pub ocr_provider: String,
    pub ocr_model: String,
    pub ocr_max_pages: usize,
    pub ocr_timeout_seconds: u64,
    pub validation_providers: String,
    pub gemini_model: String,
    pub xai_model: String,
}

fn flag(v: String) -> bool {
    matches!(
        v.trim().to_lowercase().as_str(),
        "1" | "on" | "true" | "yes"
    )
}

fn nonempty(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

pub fn expand(path: PathBuf) -> PathBuf {
    if let Ok(rest) = path.strip_prefix("~")
        && let Some(home) = env::home_dir()
    {
        return home.join(rest);
    }
    path
}

impl Settings {
    pub fn from_env(workspace: Option<PathBuf>) -> Result<Self> {
        let path = workspace
            .or_else(|| env::var_os("LLM_KG_WORKSPACE").map(PathBuf::from))
            .unwrap_or(env::current_dir()?);
        let workspace = std::path::absolute(expand(path))?;
        let workspace = if workspace.try_exists()? {
            fs::canonicalize(workspace)?
        } else {
            workspace
        };
        let path = env::var_os("LLM_KG_CONFIG")
            .map(PathBuf::from)
            .unwrap_or_else(|| workspace.join("llm_kg.toml"));
        let raw: toml::Table = if path.try_exists()? {
            toml::from_str(&fs::read_to_string(&path)?)?
        } else {
            toml::Table::new()
        };
        for key in [
            "llm",
            "database",
            "embedding",
            "query",
            "ontology",
            "governance",
            "kee",
            "ocr",
            "validation",
        ] {
            ensure!(
                raw.get(key).is_none_or(toml::Value::is_table),
                "[{key}] must be a TOML table"
            )
        }
        let get = |name: &str, section: &str, key: &str, default: &str| {
            env::var(format!("LLM_KG_{name}"))
                .ok()
                .and_then(nonempty)
                .or_else(|| {
                    raw.get(section)?
                        .get(key)
                        .map(|v| {
                            v.as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| v.to_string())
                        })
                        .and_then(nonempty)
                })
                .unwrap_or_else(|| default.into())
        };
        let llm_provider = get(
            "PROVIDER",
            "llm",
            "provider",
            if env::var("OPENAI_API_KEY").ok().and_then(nonempty).is_some() {
                "openai"
            } else {
                "mock"
            },
        );
        let openai_model = get("OPENAI_MODEL", "llm", "openai_model", "gpt-4.1-mini");
        let embedding_dimensions =
            get("EMBEDDING_DIMENSIONS", "embedding", "dimensions", "1536").parse()?;
        ensure!(
            embedding_dimensions > 0,
            "embedding dimensions must be positive"
        );
        Ok(Self {
            database_url: nonempty(get("DATABASE_URL", "database", "url", "")),
            llm_fallback_to_mock: flag(get(
                "OPENAI_FALLBACK_TO_MOCK",
                "llm",
                "fallback_to_mock",
                "false",
            )),
            embedding_provider: get("EMBEDDING_PROVIDER", "embedding", "provider", &llm_provider),
            embedding_model: get(
                "EMBEDDING_MODEL",
                "embedding",
                "model",
                "text-embedding-3-small",
            ),
            embedding_dimensions,
            top_k: get("TOP_K", "query", "top_k", "5").parse()?,
            query_default_mode: get("QUERY_MODE", "query", "default_mode", "local"),
            ontology_profile: get("ONTOLOGY_PROFILE", "ontology", "profile", "generic"),
            governance_enforce_evidence: flag(get(
                "ENFORCE_EVIDENCE",
                "governance",
                "enforce_evidence",
                "true",
            )),
            governance_enforce_relation_trace: flag(get(
                "ENFORCE_RELATION_TRACE",
                "governance",
                "enforce_relation_trace",
                "true",
            )),
            kee_workspace: nonempty(get("KEE_WORKSPACE", "kee", "workspace", ""))
                .map(|s| expand(s.into())),
            kee_enable_direct_adapter: flag(get(
                "KEE_ENABLE_DIRECT_ADAPTER",
                "kee",
                "enable_direct_adapter",
                "true",
            )),
            ocr_provider: get("OCR_PROVIDER", "ocr", "provider", "none"),
            ocr_model: get("OCR_MODEL", "ocr", "model", &openai_model),
            ocr_max_pages: get("OCR_MAX_PAGES", "ocr", "max_pages", "25").parse()?,
            ocr_timeout_seconds: get("OCR_TIMEOUT_SECONDS", "ocr", "timeout_seconds", "30")
                .parse()?,
            validation_providers: get(
                "VALIDATION_PROVIDERS",
                "validation",
                "providers",
                "gemini,xai",
            ),
            gemini_model: get(
                "GEMINI_MODEL",
                "validation",
                "gemini_model",
                "gemini-2.5-flash",
            ),
            xai_model: get("XAI_MODEL", "validation", "xai_model", "grok-4.3"),
            workspace,
            llm_provider,
            openai_model,
        })
    }

    pub fn prompt(&self, name: &str) -> Result<String> {
        ensure!(
            name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
            "Invalid prompt name"
        );
        let path = self
            .workspace
            .join("config/prompts")
            .join(format!("{name}.md"));
        if path.try_exists()? {
            return Ok(fs::read_to_string(path)?);
        }
        macro_rules! bundled {
            ($($key:literal),*) => {
                match name {
                    $($key => Ok(include_str!(concat!("../config/prompts/", $key, ".md")).into()),)*
                    _ => bail!("Prompt not found: {}", path.display()),
                }
            };
        }
        bundled!(
            "answer_basic",
            "answer_local",
            "generate_wiki_page",
            "extract_claims",
            "extract_entities",
            "extract_relations",
            "ingest",
            "chunk_summary",
            "repair_graph",
            "summarize_source",
            "cross_validate"
        )
    }
}
