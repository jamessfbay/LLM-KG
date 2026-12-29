use llm_kg::*;
use serde_json::Value;
use std::{fs, path::Path, process::Command};
use tempfile::TempDir;

pub const HOUSING: &str = "SB 330 affects Housing Project Alpha. Palo Alto Planning Department supports Housing Project Alpha. Housing Project Alpha requires Traffic Study.";

pub fn workspace() -> (TempDir, Settings) {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Settings::from_env(Some(dir.path().into())).unwrap();
    s.database_url = None;
    s.llm_provider = "mock".into();
    s.embedding_provider = "mock".into();
    s.embedding_dimensions = 1536;
    s.ocr_provider = "none".into();
    fs::write(dir.path().join("housing.md"), HOUSING).unwrap();
    (dir, s)
}
pub fn claw() -> Value {
    serde_json::from_str(include_str!("../fixtures/claw.json")).unwrap()
}
pub fn cli(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_llm-kg"));
    cmd.env_clear()
        .env("LLM_KG_PROVIDER", "mock")
        .env("LLM_KG_WORKSPACE", dir);
    cmd
}
