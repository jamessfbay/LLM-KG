//! Local evidence-governed knowledge graph and NOX context provider.
mod database;
mod extraction;
mod governance;
mod ingest;
pub mod models;
mod ontology;
pub use ontology::OntologyIssue;
mod providers;
mod quality;
pub mod readers;
mod retrieval;
pub mod rpc;
pub mod runtime;
mod settings;
mod storage;
mod validation;
mod wiki;

pub use database::Database;
pub use extraction::{Knowledge, LanguageModel, Mock};
pub use models::*;
pub use providers::OpenAi;
pub use retrieval::build_context_bundle;
pub use settings::Settings;
pub use storage::{Record, Store};
pub use validation::ClaimValidator;

use anyhow::{Context, Result, bail, ensure};
use chrono::Utc;
use indexmap::IndexMap;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, from_value, json};
use sha2::{Digest, Sha256};
use std::sync::LazyLock;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

pub fn stable_id(prefix: &str, value: &str) -> String {
    let hash = format!("{:x}", sha1::Sha1::digest(value));
    format!("{prefix}_{}", &hash[..12])
}

fn sha256(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn slug(name: &str) -> String {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new("[^a-z0-9]+").unwrap());
    let text = RE
        .replace_all(&name.to_lowercase(), "-")
        .trim_matches('-')
        .to_string();
    if text.is_empty() {
        "untitled".into()
    } else {
        text
    }
}

fn truncate(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn string(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn normalize(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn round4(x: f64) -> f64 {
    (x * 10000.).round_ties_even() / 10000.
}

fn tokens(s: &str) -> Vec<String> {
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new("[a-z0-9_]+").unwrap());
    WORD.find_iter(&s.to_lowercase())
        .map(|m| m.as_str().into())
        .collect()
}

impl Settings {
    pub fn store(&self) -> Store {
        Store(self.workspace.clone())
    }

    pub fn database(&self) -> Option<Database> {
        self.database_url.clone().map(Database)
    }

    pub fn llm(&self) -> Result<Box<dyn LanguageModel>> {
        match self.llm_provider.as_str() {
            "mock" => Ok(Box::new(Mock)),
            "openai" => Ok(Box::new(OpenAi::new(self.clone())?)),
            p => bail!("Unsupported LLM provider: {p}"),
        }
    }
}
