use super::*;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
pub struct Store(pub PathBuf);

mod sealed {
    pub trait Sealed {}
}

pub trait Record: sealed::Sealed + Serialize + serde::de::DeserializeOwned {
    const FILE: &'static str;
    const TABLE: &'static str;
    fn id(&self) -> &str;
}
macro_rules! records {
    ($($ty:ty => $file:literal, $table:literal);+ $(;)?) => {
        $(
            impl sealed::Sealed for $ty {}
            impl Record for $ty {
                const FILE: &'static str = concat!($file, ".jsonl");
                const TABLE: &'static str = $table;
                fn id(&self) -> &str { &self.id }
            }
        )+
        pub const FILES: &[&str] = &[$(<$ty>::FILE),+];
    };
}
records! {
    Entity => "nodes", "entities";
    Relation => "edges", "relationships";
    Claim => "claims", "claims";
    Evidence => "evidence", "evidence";
    Document => "documents", "documents";
    WikiPage => "wiki_pages", "wiki_pages";
    UpdateProposalDraft => "proposals", "update_proposals";
    AuditEvent => "audit_events", "audit_events";
    ReasoningTrace => "reasoning_traces", "reasoning_traces";
    CrossValidationRun => "cross_validation_runs", "";
}

pub(crate) fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("Missing parent directory")?;
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}
pub(crate) fn lock(path: &Path, wait: bool) -> Result<File> {
    fs::create_dir_all(path.parent().context("Missing lock directory")?)?;
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    if wait {
        file.lock()?
    } else {
        file.try_lock()?
    }
    Ok(file)
}

impl Store {
    pub fn load<T: Record>(&self) -> Result<Vec<T>> {
        let path = self.0.join("graph_store").join(T::FILE);
        if !path.try_exists()? {
            return ledger::merge(self, vec![]);
        }
        let mut items = vec![];
        for (i, line) in BufReader::new(File::open(&path)?).lines().enumerate() {
            let line = line?;
            if !line.trim().is_empty() {
                items.push(serde_json::from_str(&line).with_context(|| {
                    format!("Invalid JSONL record in {}:{}", path.display(), i + 1)
                })?)
            }
        }
        ledger::merge(self, items)
    }

    pub fn by_id<T: Record>(&self) -> Result<IndexMap<String, T>> {
        Ok(self
            .load::<T>()?
            .into_iter()
            .map(|v| (v.id().into(), v))
            .collect())
    }

    pub fn upsert<T: Record>(&self, items: &[T]) -> Result<()> {
        if ledger::logged::<T>() {
            return ledger::append(self, items);
        }
        let _guard = index::write_lock(&self.0)?;
        if timeline::tracked::<T>() {
            timeline::baseline(self)?;
            self.upsert_locked(items)?;
            timeline::single(self, items)
        } else {
            self.upsert_locked(items)
        }
    }
    pub(crate) fn upsert_locked<T: Record>(&self, items: &[T]) -> Result<()> {
        let stamp = index::before::<T>(self)?;
        let path = self.0.join("graph_store").join(T::FILE);
        if items.is_empty() && path.try_exists()? {
            return Ok(());
        }
        let _lock = lock(
            &self.0.join(".llm_kg").join(format!("{}.lock", T::FILE)),
            true,
        )?;
        let old = self.load::<T>()?;
        let rows: IndexMap<_, _> = old.iter().chain(items).map(|v| (v.id(), v)).collect();
        let mut buf = vec![];
        for v in rows.values() {
            serde_json::to_writer(&mut buf, v)?;
            buf.push(b'\n')
        }
        atomic(&path, &buf)?;
        if let Err(e) = index::delta(self, items, &stamp) {
            eprintln!("Index refresh deferred: {e}");
        }
        Ok(())
    }

    pub fn counts(&self) -> Result<BTreeMap<String, usize>> {
        let mut counts = BTreeMap::new();
        for name in FILES {
            if *name == ReasoningTrace::FILE {
                counts.insert(name.to_string(), self.load::<ReasoningTrace>()?.len());
                continue;
            }
            if *name == AuditEvent::FILE {
                counts.insert(name.to_string(), self.load::<AuditEvent>()?.len());
                continue;
            }
            let path = self.0.join("graph_store").join(name);
            let mut count = 0;
            if path.try_exists()? {
                for line in BufReader::new(File::open(path)?).lines() {
                    if !line?.trim().is_empty() {
                        count += 1
                    }
                }
            }
            counts.insert(name.to_string(), count);
        }
        Ok(counts)
    }

    pub fn save_page(&self, page: &WikiPage) -> Result<()> {
        let p = Path::new(&page.path);
        ensure!(
            p.starts_with("wiki")
                && p.extension().is_some_and(|x| x == "md")
                && p.components()
                    .all(|c| matches!(c, std::path::Component::Normal(_))),
            "Invalid wiki path"
        );
        let mut path = self.0.clone();
        for part in p.components() {
            path.push(part);
            ensure!(!path.is_symlink(), "Symlink in wiki path")
        }
        atomic(&path, page.content_md.as_bytes())
    }

    pub fn pages(&self) -> Result<Vec<WikiPage>> {
        let dir = self.0.join("wiki");
        if !dir.try_exists()? {
            return Ok(vec![]);
        }
        let links = Regex::new(r"\[\[([^\]]+)\]\]")?;
        let sources = Regex::new(r"source_id:\s*`?([A-Za-z0-9_.:-]+)")?;
        let mut pages: Vec<WikiPage> = vec![];
        for entry in walkdir::WalkDir::new(dir) {
            let entry = entry?;
            let p = entry.path();
            if !entry.file_type().is_file()
                || p.extension().is_none_or(|s| s != "md")
                || matches!(entry.file_name().to_str(), Some("index.md" | "log.md"))
            {
                continue;
            }
            let text = fs::read_to_string(p)?;
            let id = p.file_stem().unwrap().to_string_lossy();
            let title = text
                .lines()
                .find_map(|l| l.strip_prefix("# "))
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| wiki::title_case(&id.replace(['-', '_'], " ")));
            let page_type = match p
                .parent()
                .and_then(Path::file_name)
                .and_then(|x| x.to_str())
            {
                Some("concepts") => "concept",
                Some("entities") => "entity",
                Some("synthesis") => "synthesis",
                Some("comparisons") => "comparison",
                _ => "source",
            };
            let wikilinks: Vec<_> = links
                .captures_iter(&text)
                .map(|c| c[1].to_string())
                .collect();
            let source_ids: Vec<_> = sources
                .captures(&text)
                .map(|c| c[1].to_string())
                .into_iter()
                .collect();
            pages.push(from_value(json!({
                "id": id,
                "title": title,
                "page_type": page_type,
                "content_md": text,
                "path": p.strip_prefix(&self.0)?,
                "wikilinks": wikilinks,
                "source_ids": source_ids,
                "updated_at": chrono::DateTime::<Utc>::from(entry.metadata()?.modified()?)
            }))?);
        }
        pages.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(pages)
    }

    pub fn publish(&self, pages: &[WikiPage], message: &str) -> Result<()> {
        let _guard = lock(&self.0.join(".llm_kg/wiki.lock"), true)?;
        for page in pages {
            self.save_page(page)?
        }
        let mut pages = self.pages()?;
        pages.sort_by_key(|p| (p.page_type.clone(), p.title.to_lowercase()));
        let mut index = String::from("# LLM-KG Index\n\n");
        for p in pages {
            index.push_str(&format!("- [{}]({}) `{}`\n", p.title, p.path, p.page_type))
        }
        atomic(&self.0.join("wiki/index.md"), index.as_bytes())?;
        let log = self.0.join("wiki/log.md");
        if !log.try_exists()? {
            atomic(&log, b"# LLM-KG Log\n\n")?
        }
        ensure!(!log.is_symlink(), "Invalid wiki log");
        writeln!(
            OpenOptions::new().append(true).open(log)?,
            "- {} {message}",
            Utc::now().to_rfc3339()
        )?;
        Ok(())
    }
}

impl Settings {
    pub(crate) fn get<T: Record>(&self, id: &str) -> Result<Option<T>> {
        if let Some(db) = self.database()
            && !T::TABLE.is_empty()
            && let Some(v) = db.get::<T>(id)?
        {
            return Ok(Some(v));
        }
        if let Some(v) = ledger::get::<T>(&self.store(), id)? {
            return Ok(Some(v));
        }
        Ok(self.store().load::<T>()?.into_iter().find(|v| v.id() == id))
    }
    pub(crate) fn save<T: Record>(&self, value: &T) -> Result<()> {
        if let Some(db) = self.database()
            && !T::TABLE.is_empty()
        {
            db.save(value)?
        }
        self.store().upsert(std::slice::from_ref(value))
    }
}
