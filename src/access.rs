//! Operator-owned policy. Client requests cannot select a directory or role.
use super::*;
use subtle::ConstantTimeEq;

#[derive(Deserialize, Copy, Clone, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Health,
    Reader,
    Writer,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    tenant: String,
    role: Role,
    token_env: String,
}
pub struct Grant {
    pub root: PathBuf,
    pub role: Role,
    token: String,
}
impl Grant {
    pub fn matches(&self, bearer: &[u8]) -> bool {
        bool::from(bearer.ct_eq(self.token.as_bytes()))
    }
    fn new(root: PathBuf, role: Role, token: &str) -> Result<Self> {
        ensure!(
            token.len() >= 32 && token.bytes().all(|b| b.is_ascii_graphic()),
            "RPC token must contain at least 32 printable ASCII characters"
        );
        Ok(Self {
            root,
            role,
            token: format!("Bearer {token}"),
        })
    }
}
pub fn grants(root: PathBuf, token: &str) -> Result<Vec<Grant>> {
    let Some(policy) = std::env::var_os("LLM_KG_TENANTS") else {
        return Ok(vec![Grant::new(root, Role::Reader, token)?]);
    };
    let entries: Vec<Entry> = serde_json::from_slice(&fs::read(policy)?)?;
    ensure!(!entries.is_empty(), "Empty tenant policy");
    let mut secrets = HashSet::new();
    let mut grants = vec![];
    for e in entries {
        ensure!(
            (1..=64).contains(&e.tenant.len())
                && e.tenant
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"-_".contains(&c)),
            "Invalid tenant slug"
        );
        let key = std::env::var(e.token_env).context("Missing tenant credential")?;
        ensure!(secrets.insert(key.clone()), "Duplicate tenant credential");
        let mut dir = root.clone();
        for part in ["tenants", &e.tenant] {
            dir.push(part);
            ensure!(!dir.is_symlink(), "Tenant directories must not be symlinks");
            fs::create_dir_all(&dir)?;
        }
        for part in ["graph_store", ".llm_kg", "wiki"] {
            ensure!(!dir.join(part).is_symlink(), "Invalid tenant workspace");
        }
        grants.push(Grant::new(dir, e.role, &key)?)
    }
    Ok(grants)
}
