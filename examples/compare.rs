//! End-to-end CLI benchmark. See docs/performance.md for setup and limitations.
use anyhow::{Context, Result, bail, ensure};
use clap::Parser;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

#[derive(Parser)]
struct Options {
    /// Python interpreter with the dependencies of the previous version.
    #[arg(long)]
    python: Option<PathBuf>,
    /// Previous Rust executable, or Python src/ directory when --python is set.
    #[arg(long)]
    baseline: PathBuf,
    /// Path to the release-mode Rust CLI.
    #[arg(long, default_value = "target/release/llm-kg")]
    rust: PathBuf,
    #[arg(long, default_value_t = 7)]
    runs: usize,
}

// Each document has ten distinct exact quotes. Offsets are ASCII character counts.
fn fixture(path: &Path, count: usize) -> Result<()> {
    let mut docs = Vec::new();
    let mut claims = Vec::new();
    let mut evidence = Vec::new();
    for i in 0..count {
        let source = format!("doc_{i:04}");
        let quotes: Vec<_> = (0..10)
            .map(|j| {
                format!(
                    "Project {i:04} requires permit {j} for district {}.",
                    i % 50
                )
            })
            .collect();
        let content = quotes.join("\n");
        let hash = format!("{:x}", Sha256::digest(content.as_bytes()));
        docs.push(json!({
            "id": source, "title": source, "source_type": "txt",
            "source_path": format!("{source}.txt"), "content": content, "hash": hash
        }));
        let mut offset = 0;
        for (j, quote) in quotes.iter().enumerate() {
            let id = format!("ev_{i:04}_{j}");
            claims.push(json!({
                "id": format!("claim_{i:04}_{j}"), "text": quote,
                "confidence": 0.91, "source_ids": [source], "evidence_ids": [id]
            }));
            evidence.push(json!({
                "id": id, "quote": quote, "source_id": source, "source_content_hash": hash,
                "quote_start": offset, "quote_end": offset + quote.len(), "confidence": 0.91
            }));
            offset += quote.len() + 1;
        }
    }
    let payload = json!({
        "format": "llm-kg-import", "request_id": "bench",
        "documents": docs, "claims": claims, "evidence": evidence
    });
    fs::write(path, serde_json::to_vec(&payload)?)?;
    Ok(())
}

struct Sample {
    ms: f64,
    mib: f64,
    output: Vec<u8>,
}

impl Options {
    fn measure(&self, python: bool, workspace: &Path, args: &[&str]) -> Result<Sample> {
        let mut cmd = Command::new("/usr/bin/time");
        cmd.env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C")
            .env("LLM_KG_PROVIDER", "mock")
            .env("LLM_KG_EMBEDDING_PROVIDER", "mock")
            .arg(if cfg!(target_os = "macos") {
                "-l"
            } else {
                "-v"
            });
        if python && self.python.is_none() {
            cmd.arg(&self.baseline);
        } else if let Some(interpreter) = self.python.as_ref().filter(|_| python) {
            cmd.env("PYTHONPATH", &self.baseline)
                .env("PYTHONHASHSEED", "0")
                .arg(interpreter)
                .args(["-m", "llm_kg"]);
        } else {
            cmd.arg(&self.rust);
        }
        cmd.args(["--workspace"]).arg(workspace).args(args);
        let start = Instant::now();
        let result = cmd.output()?;
        let ms = start.elapsed().as_secs_f64() * 1e3;
        let stats = String::from_utf8(result.stderr)?;
        ensure!(result.status.success(), "{stats}");
        let mib = if cfg!(target_os = "macos") {
            stats
                .lines()
                .find_map(|l| l.trim().strip_suffix("maximum resident set size"))
                .context("No peak RSS from BSD time")?
                .trim()
                .parse::<f64>()?
                / 1048576.
        } else {
            stats
                .lines()
                .find_map(|l| l.trim().strip_prefix("Maximum resident set size (kbytes):"))
                .context("No peak RSS from GNU time")?
                .trim()
                .parse::<f64>()?
                / 1024.
        };
        Ok(Sample {
            ms,
            mib,
            output: result.stdout,
        })
    }

    fn compare(&self, name: &str, workspace: &Path, args: &[&str]) -> Result<()> {
        let mut samples = [Vec::new(), Vec::new()];
        for round in 0..=self.runs {
            let mut expected = None;
            for engine in if round % 2 == 0 { [0, 1] } else { [1, 0] } {
                let fresh = (args[0] == "ingest").then(tempfile::tempdir).transpose()?;
                let dir = fresh.as_ref().map_or(workspace, |t| t.path());
                let sample = self.measure(engine == 0, dir, args)?;
                let output = comparable(&sample.output, args)?;
                if let Some(reference) = &expected {
                    ensure!(reference == &output, "Different CLI results for {name}");
                } else {
                    expected = Some(output);
                }
                if round != 0 {
                    samples[engine].push(sample);
                }
            }
        }
        let [py, rust] = samples.map(|v| {
            let median = |mut values: Vec<f64>| {
                values.sort_by(f64::total_cmp);
                values[values.len() / 2]
            };
            (
                median(v.iter().map(|s| s.ms).collect()),
                median(v.iter().map(|s| s.mib).collect()),
            )
        });
        println!(
            "| {name} | {:.2} | {:.2} | {:.2}× | {:.2} | {:.2} | {:.1}% |",
            py.0,
            rust.0,
            py.0 / rust.0,
            py.1,
            rust.1,
            100. * (1. - rust.1 / py.1)
        );
        Ok(())
    }
}

fn comparable(output: &[u8], args: &[&str]) -> Result<Value> {
    if args[0] == "ingest" {
        return Ok(Value::String(String::from_utf8(output.to_vec())?));
    }
    let mut data: Value = serde_json::from_slice(output)?;
    match args[1] {
        "context" => {
            ensure!(data["facts"].as_array().is_some_and(|v| v.len() == 5));
            data["captured_at"] = Value::Null;
        }
        "query" => {
            ensure!(data["hits"].as_array().is_some_and(|v| v.len() == 5));
            data["evidence"]
                .as_array_mut()
                .context("Missing evidence")?
                .sort_by_key(|item| item["id"].to_string());
        }
        "stats" | "lint" => (),
        _ => bail!("Unknown benchmark"),
    }
    Ok(data)
}

fn main() -> Result<()> {
    let opt = Options::parse();
    ensure!(
        opt.runs > 0 && opt.runs % 2 == 1,
        "Use an odd number of measured runs"
    );
    ensure!(
        if opt.python.is_some() {
            opt.baseline.join("llm_kg/__main__.py").is_file()
        } else {
            opt.baseline.is_file()
        },
        "Expected a Rust executable or Python source directory"
    );
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let md = root.join("note.md");
    fs::write(
        &md,
        "Project Alpha requires Policy Beta. Policy Beta affects Project Alpha.",
    )?;
    let bulk = root.join("bulk.json");
    fixture(&bulk, 1000)?;
    let dir = root.join("workspace");
    fs::create_dir(&dir)?;
    let ingest = ["ingest", bulk.to_str().context("Non-UTF8 path")?];
    // Seed both readers from the same baseline files.
    opt.measure(true, &dir, &ingest)?;
    let label = if opt.python.is_some() {
        "Python"
    } else {
        "Prior Rust"
    };
    println!("| CLI | {label} ms | Rust ms | Speedup | {label} MiB | Rust MiB | RSS saved |");
    println!("|---|---:|---:|---:|---:|---:|---:|");
    opt.compare(
        "Markdown ingest",
        &dir,
        &["ingest", md.to_str().context("Non-UTF8 path")?],
    )?;
    opt.compare("CLAW ingest", &dir, &ingest)?;
    let question = "Project 0042 permit";
    opt.compare("context", &dir, &["--json", "context", question])?;
    opt.compare(
        "query",
        &dir,
        &["--json", "query", question, "--mode", "local"],
    )?;
    opt.compare("lint", &dir, &["--json", "lint"])?;
    // Legacy stats rebuilds its evidence index for every claim. Bound its input separately.
    let small = root.join("small");
    fs::create_dir(&small)?;
    fixture(&bulk, 100)?;
    opt.measure(true, &small, &ingest)?;
    opt.compare("stats (1k)", &small, &["--json", "stats"])?;
    Ok(())
}
