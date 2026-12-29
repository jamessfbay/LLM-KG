use super::*;
use quick_xml::{Reader, events::Event};
use std::{
    io::{Cursor, Read},
    sync::{Arc, mpsc},
    time::Duration,
};

pub fn read_source(path: &Path, settings: &Settings) -> Result<Document> {
    ensure!(
        !path.is_dir(),
        "Expected a file, got directory: {}",
        path.display()
    );
    let bytes = fs::read(path).with_context(|| format!("Cannot read {}", path.display()))?;
    let hash = sha256(&bytes);
    let kind = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    let (content, metadata) = match kind.as_str() {
        "txt" | "md" => (
            String::from_utf8(bytes)?
                .replace("\r\n", "\n")
                .replace('\r', "\n"),
            json!({}),
        ),
        "docx" => (docx(&bytes)?, json!({})),
        "pdf" => pdf(bytes, settings)?,
        _ => bail!(
            "Unsupported source type '.{kind}'. Supported: .txt, .md, .docx, .pdf, llm-kg-import JSON"
        ),
    };
    ensure!(
        !content.trim().is_empty(),
        "Source is empty: {}",
        path.display()
    );
    Ok(from_value(json!({
        "id": stable_id("doc",&hash),
        "title": path.file_stem().unwrap_or_default().to_string_lossy(),
        "content": content,
        "metadata": metadata,
        "source_type": kind,
        "source_path": path,
        "hash": hash
    }))?)
}

fn docx(bytes: &[u8]) -> Result<String> {
    let mut xml = String::new();
    zip::ZipArchive::new(Cursor::new(bytes))?
        .by_name("word/document.xml")?
        .read_to_string(&mut xml)?;
    let mut r = Reader::from_str(&xml);
    let mut paragraphs = vec![];
    let mut s = String::new();
    let mut text = false;
    let mut tables = 0;
    let mut cells = vec![];
    let mut cell = vec![];
    loop {
        match r.read_event()? {
            Event::Start(el) => match el.local_name().as_ref() {
                b"tbl" => tables += 1,
                b"p" => s.clear(),
                b"t" => text = true,
                _ => (),
            },
            Event::Empty(el) => match el.local_name().as_ref() {
                b"tab" => s.push('\t'),
                b"br" | b"cr" => s.push('\n'),
                _ => (),
            },
            Event::Text(t) if text => s.push_str(&t.decode()?),
            Event::CData(t) if text => s.push_str(&t.decode()?),
            Event::GeneralRef(t) if text => {
                s.push_str(&quick_xml::escape::unescape(&format!("&{};", t.decode()?))?)
            }
            Event::End(el) => match el.local_name().as_ref() {
                b"tbl" => tables -= 1,
                b"t" => text = false,
                b"p" if tables > 0 => cell.push(std::mem::take(&mut s)),
                b"tc" if tables > 0 => {
                    cells.push(cell.join(" "));
                    cell.clear();
                }
                b"tr" if tables > 0 => {
                    paragraphs.push(cells.join("\t"));
                    cells.clear();
                }
                b"p" if tables == 0 && !s.trim().is_empty() => {
                    paragraphs.push(std::mem::take(&mut s))
                }
                _ => (),
            },
            Event::Eof => break,
            _ => (),
        }
    }
    Ok(paragraphs.join("\n"))
}

fn native(doc: &pdf_extract::Document, n: u32) -> Result<String> {
    let mut text = String::new();
    pdf_extract::output_doc_page(doc, &mut pdf_extract::PlainTextOutput::new(&mut text), n)?;
    Ok(text)
}

fn render(bytes: &[u8], n: u32) -> Result<Vec<u8>> {
    use hayro::{
        PixmapSettings, RenderCache, hayro_syntax::Pdf, vello_cpu::color::palette::css::WHITE,
    };
    let pdf =
        Pdf::new(bytes.to_vec()).map_err(|e| anyhow::anyhow!("Unable to render PDF: {e:?}"))?;
    let page = pdf
        .pages()
        .get(n as usize - 1)
        .context("Missing PDF page")?;
    let pixmap = hayro::render(
        page,
        &RenderCache::new(),
        &Default::default(),
        &Default::default(),
        &PixmapSettings {
            x_scale: 2.,
            y_scale: 2.,
            bg_color: WHITE,
        },
    );
    Ok(pixmap.into_png()?)
}

// Only the CLI registers itself as a worker. A library consumer may have its
// own main function, so never assume that its executable accepts our arguments.
static WORKER: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

#[doc(hidden)]
pub fn register_pdf_worker() -> Result<()> {
    let _ = WORKER.set(std::env::current_exe()?);
    Ok(())
}

#[doc(hidden)]
pub fn pdf_worker(page: u32) -> Result<()> {
    let mut bytes = vec![];
    std::io::stdin().read_to_end(&mut bytes)?;
    let doc = pdf_extract::Document::load_mem(&bytes)?;
    print!("{}", native(&doc, page)?);
    Ok(())
}

// File-backed streams avoid a full pipe blocking the worker before it exits.
// Use the same source snapshot for every page, including OCR.
fn isolated_page(
    exe: &Path,
    source: &mut fs::File,
    page: u32,
    timeout: Duration,
) -> Result<Option<String>> {
    use std::io::Seek;
    use std::process::Command;
    let mut output = tempfile::tempfile()?;
    source.rewind()?;
    let mut child = Command::new(exe)
        .arg("--internal-pdf-page")
        .arg(page.to_string())
        .env_clear()
        .stdin(source.try_clone()?)
        .stdout(output.try_clone()?)
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let start = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "PDF worker failed ({status})");
            output.rewind()?;
            let mut text = String::new();
            output.read_to_string(&mut text)?;
            return Ok(Some(text));
        }
        if start.elapsed() >= timeout {
            let _ = child.kill();
            child.wait()?;
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn in_process(
    doc: Arc<pdf_extract::Document>,
    page: u32,
    timeout: Duration,
) -> Result<Option<String>> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new().spawn(move || {
        let _ = tx.send(native(&doc, page));
    })?;
    match rx.recv_timeout(timeout) {
        Ok(result) => result.map(Some),
        Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
        Err(mpsc::RecvTimeoutError::Disconnected) => bail!("PDF extraction worker failed"),
    }
}

fn pdf(bytes: Vec<u8>, s: &Settings) -> Result<(String, Value)> {
    let doc = Arc::new(pdf_extract::Document::load_mem(&bytes)?);
    let count = doc.get_pages().len() as u32;
    let timeout = std::env::var("LLM_KG_PDF_PAGE_TIMEOUT_SECONDS")
        .unwrap_or_else(|_| "2".into())
        .parse::<f64>()?;
    let duration = Duration::try_from_secs_f64(timeout)?;
    let mut warnings = vec![];
    let mut pages = vec![];
    let mut regions = vec![];
    let mut texts = vec![];
    let mut coverage = json!({
        "total_pages": count,
        "native_pages": 0,
        "ocr_pages": 0,
        "text_pages": 0,
        "timeout_pages": 0,
        "failed_pages": 0
    });
    let mut attempts = 0;
    let mut skipped = 0;
    let mut snapshot = if let Some(exe) = WORKER.get() {
        use std::io::Write;
        let mut file = tempfile::tempfile()?;
        file.write_all(&bytes)?;
        Some((exe, file))
    } else {
        None
    };
    for n in 1..=count {
        let result = if duration.is_zero() {
            Ok(None)
        } else if let Some((exe, source)) = &mut snapshot {
            isolated_page(exe, source, n, duration)
        } else {
            in_process(doc.clone(), n, duration)
        };
        let (mut mode, mut text, error) = match result {
            Ok(Some(text)) => ("native_text", text, None),
            Ok(None) => {
                let msg = format!("Page {n} text extraction timed out after {timeout}s");
                ("timeout_placeholder", format!("[{msg}]"), Some(msg))
            }
            Err(err) => {
                let msg = format!("Page {n} text extraction failed: {err}");
                ("failed_placeholder", format!("[{msg}]"), Some(msg))
            }
        };
        if (error.is_some()
            || text.trim().is_empty()
            || std::env::var("LLM_KG_OCR_LAYOUT").as_deref() == Ok("1"))
            && s.ocr_provider != "none"
        {
            if s.ocr_provider != "openai" {
                warnings.push(format!("Unsupported OCR provider: {}", s.ocr_provider))
            } else if std::env::var("OPENAI_API_KEY")
                .unwrap_or_default()
                .is_empty()
            {
                warnings.push("OpenAI OCR requested but OPENAI_API_KEY is not set.".into())
            } else if attempts >= s.ocr_max_pages {
                skipped += 1
            } else {
                attempts += 1;
                match render(&bytes, n)
                    .and_then(|image| OpenAi::new(s.clone())?.ocr(&image, n))
                    .and_then(|raw| layout::ocr_page(&raw, n))
                {
                    Ok((t, boxes)) if !t.trim().is_empty() => {
                        regions.extend(boxes);
                        mode = "ocr_text";
                        text = t.trim().into()
                    }
                    Ok(_) => warnings.push(format!("OpenAI OCR returned no text for page {n}.")),
                    Err(e) => warnings.push(format!("OpenAI OCR failed for page {n}: {e}")),
                }
            }
        }
        let ocr = mode == "ocr_text";
        pages.push(json!({
            "page_number": n,
            "mode": mode,
            "ocr_provider": ocr.then_some("openai"),
            "error": error,
            "char_count": text.chars().count()
        }));
        if text.trim().is_empty() {
            continue;
        }
        let key = match mode {
            "native_text" => "native_pages",
            "ocr_text" => "ocr_pages",
            "timeout_placeholder" => "timeout_pages",
            _ => "failed_pages",
        };
        coverage[key] = json!(coverage[key].as_u64().unwrap() + 1);
        let suffix = if ocr { " | provider=openai" } else { "" };
        texts.push(format!("[Page {n} | {mode}{suffix}]\n{}", text.trim()));
    }
    let real = coverage["native_pages"].as_u64().unwrap() + coverage["ocr_pages"].as_u64().unwrap();
    ensure!(
        real > 0,
        "Source is empty: PDF text extraction failed for all pages. {}",
        warnings.join(" ")
    );
    coverage["text_pages"] = json!(real);
    warnings.dedup();
    if skipped > 0 {
        warnings.push(format!(
            "OCR max page cap skipped {skipped} timeout/failed pages."
        ))
    }
    Ok((
        texts.join("\n\n"),
        json!({
            "pdf_page_coverage": coverage,
            "pdf_page_status": pages, "ocr_regions":regions,
            "warnings": warnings
        }),
    ))
}

pub fn chunk_document(doc: &Document, max_chars: usize, overlap: usize) -> Result<Vec<TextUnit>> {
    ensure!(max_chars > overlap, "Chunk size must exceed overlap");
    let chars: Vec<char> = normalize(&doc.content).chars().collect();
    let mut start = 0;
    let mut units = vec![];
    while start < chars.len() {
        let mut end = start.saturating_add(max_chars).min(chars.len());
        if end < chars.len()
            && let Some(boundary) = chars[start..end].windows(2).rposition(|p| p == ['.', ' '])
            && boundary > max_chars / 2
            && boundary >= overlap
        {
            end = start + boundary + 1
        }
        let text = chars[start..end]
            .iter()
            .collect::<String>()
            .trim()
            .to_owned();
        if !text.is_empty() {
            let index = units.len();
            units.push(TextUnit {
                id: stable_id("tu", &format!("{}:{index}:{start}:{end}:{text}", doc.id)),
                document_id: doc.id.clone(),
                token_count: text.split_whitespace().count(),
                text,
                chunk_index: index,
                start_char: start,
                end_char: end,
                source_ids: vec![doc.id.clone()],
            })
        }
        if end == chars.len() {
            break;
        }
        start = end - overlap;
    }
    Ok(units)
}
