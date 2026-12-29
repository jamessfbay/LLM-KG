mod common;
use anyhow::{Result, bail};
use common::*;
use llm_kg::*;
use serde_json::{Value, from_value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::Path,
    thread,
    time::Duration,
};

#[test]
fn docx_paragraphs_tabs_xml_escapes_and_line_breaks() -> Result<()> {
    let (tmp, s) = workspace();
    let doc = tmp.path().join("source.docx");
    let mut writer = zip::ZipWriter::new(fs::File::create(&doc)?);
    writer.start_file("word/document.xml", zip::write::FileOptions::default())?;
    writer.write_all(br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
 <w:p><w:r><w:t>Alpha &amp; Beta</w:t><w:tab/><w:t>Project</w:t></w:r></w:p>
 <w:p><w:r><w:t>Policy</w:t><w:br/><w:t>Gamma</w:t></w:r></w:p>
 </w:body></w:document>"#)?;
    writer.finish()?;
    let d = readers::read_source(&doc, &s)?;
    assert_eq!(d.content, "Alpha & Beta\tProject\nPolicy\nGamma");
    Ok(())
}

fn pdf(path: &Path, text: &str) -> Result<()> {
    use pdf_extract::{Document as Pdf, Object, Stream, dictionary};
    let mut pdf = Pdf::with_version("1.5");
    let pages = pdf.new_object_id();
    let font =
        pdf.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica"});
    let resources = pdf.add_object(dictionary! {"Font"=>dictionary!{"F1"=>font}});
    let stream = pdf.add_object(Stream::new(
        dictionary! {},
        format!("BT /F1 12 Tf 10 100 Td ({text}) Tj ET").into_bytes(),
    ));
    let page = pdf.add_object(dictionary! {"Type"=>"Page","Parent"=>pages,"Contents"=>stream});
    pdf.objects.insert(pages,Object::Dictionary(dictionary!{"Type"=>"Pages","Kids"=>vec![page.into()],"Count"=>1,"Resources"=>resources,"MediaBox"=>vec![0.into(),0.into(),500.into(),200.into()]}));
    let catalog = pdf.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    pdf.trailer.set("Root", catalog);
    pdf.save(path)?;
    Ok(())
}

#[test]
fn pdf_text_page_provenance_and_coverage() -> Result<()> {
    let (dir, s) = workspace();
    let path = dir.path().join("page.pdf");
    pdf(&path, "Policy Beta affects Project Alpha.")?;
    let out = cli(dir.path())
        .args(["--json", "ingest"])
        .arg(&path)
        .output()?;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let r: IngestResult = serde_json::from_slice(&out.stdout)?;
    assert!(r.document.content.starts_with("[Page 1 | native_text]"));
    let result = s.query_knowledge("Policy", 10, "basic", false)?;
    assert!(result.hits.iter().any(|h| h.kind == "text_unit"
        && h.evidence_ids.contains(&r.evidence[0].id)
        && h.title.as_ref().unwrap().contains("page 1")));
    assert_eq!(r.evidence[0].page_number, Some(1));
    assert_eq!(r.evidence[0].source_mode, "native_text");
    assert!(r.wiki_page.content_md.contains("extraction_coverage"));
    assert_eq!(
        s.stats()?["extraction_quality"]["pdf_page_coverage"]["native_pages"],
        1
    );
    Ok(())
}

#[test]
fn blank_pdf_requires_text_and_ocr_key() -> Result<()> {
    let (dir, s) = workspace();
    let path = dir.path().join("blank.pdf");
    pdf(&path, "")?;
    assert!(
        readers::read_source(&path, &s)
            .unwrap_err()
            .to_string()
            .contains("empty")
    );
    let output = cli(dir.path())
        .env("LLM_KG_PDF_PAGE_TIMEOUT_SECONDS", "0")
        .env("LLM_KG_OCR_PROVIDER", "openai")
        .arg("ingest")
        .arg(&path)
        .output()?;
    assert!(!output.status.success());
    assert!(String::from_utf8(output.stderr)?.contains("OPENAI_API_KEY"));
    Ok(())
}

struct Judge;
impl ClaimValidator for Judge {
    fn validate(&self, provider: &str, items: &[Value]) -> Result<CrossValidationProviderResult> {
        assert_eq!(items[0]["evidence"][0]["evidence_id"], "ev_demo");
        if provider == "error" {
            bail!("offline")
        }
        Ok(from_value(json!({
            "provider": provider,
            "items": [{"claim_id":"claim_demo","supported":provider!="opposed","support_level":"full","citation_ok":true,"planning_fact_ok":true,"rationale":"test"}]
        }))?)
    }
}

#[test]
fn validator_consensus_requires_independent_providers() -> Result<()> {
    let (dir, s) = workspace();
    s.ingest_import_payload(Path::new("test.json"), &claw())?;
    let out = Path::new("results/test.json");
    for (names, expected) in [
        ("gemini,xai", "accepted"),
        ("gemini,gemini", "needs_review"),
        ("gemini,error", "needs_review"),
        ("gemini,opposed", "needs_review"),
        ("opposed", "rejected"),
        ("error", "error"),
    ] {
        let r = s.validate_with(Some(names), Some(1), Some(out), &Judge)?;
        assert_eq!(r.consensus[0].verdict, expected);
        assert_eq!(r.consensus[0].authority, "advisory_model_consensus");
        assert_eq!(r.results[0].authority, "advisory");
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(dir.path().join(out))?)?["id"],
            r.id
        );
    }
    assert_eq!(s.store().load::<CrossValidationRun>()?.len(), 6);
    let out = cli(dir.path())
        .args([
            "--json",
            "cross-validate",
            "--providers",
            "gemini,xai,invalid",
        ])
        .output()?;
    let r: CrossValidationRun = serde_json::from_slice(&out.stdout)?;
    assert_eq!(r.results.len(), 3);
    assert_eq!(r.consensus[0].verdict, "error");
    Ok(())
}

struct BrokenExtraction;
impl LanguageModel for BrokenExtraction {
    fn generate_wiki_page(&self, d: &Document) -> Result<WikiPage> {
        Mock.generate_wiki_page(d)
    }

    fn extract_knowledge(&self, d: &Document, page: &WikiPage) -> Result<Knowledge> {
        let mut k = Mock.extract_knowledge(d, page)?;
        k.claims[0].evidence_ids.clear();
        k.entities[0].entity_type = "unregistered".into();
        k.relations[1].predicate = "unknown".into();
        k.relations[2].object_id = "absent".into();
        Ok(k)
    }

    fn answer_question(&self, _: &str, _: &str, _: &str) -> Result<String> {
        bail!("unexpected query")
    }
}

#[test]
fn ontology_review_and_trace_enforcement() -> Result<()> {
    let (dir, s) = workspace();
    let r = s.ingest_with(&dir.path().join("housing.md"), &BrokenExtraction)?;
    assert_eq!(r.relations.len(), 1);
    assert_eq!(r.claims.len(), 2);
    assert_eq!(r.proposals.len(), 5);
    assert_eq!(r.entities[0].governance.review_state, "pending_review");
    assert_eq!(r.relations[0].governance.review_state, "pending_review");
    assert!(r.proposals.iter().any(|p| p.status == "need_more_evidence"));
    Ok(())
}

// Minimal local Responses API fixture. No provider keys or network services are used.
fn server(responses: Vec<String>) -> Result<(String, thread::JoinHandle<Vec<Value>>)> {
    raw_server(
        responses
            .into_iter()
            .map(|response| {
                json!({
                "output": [{"type":"message","content":[{"type":"output_text","text":response}]}]
            }).to_string()
            })
            .collect(),
    )
}
fn raw_server(responses: Vec<String>) -> Result<(String, thread::JoinHandle<Vec<Value>>)> {
    let socket = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/v1", socket.local_addr()?);
    socket.set_nonblocking(true)?;
    let handle = thread::spawn(move || {
        let mut requests = vec![];
        for response in responses {
            let mut conn = (0..500)
                .find_map(|_| {
                    let c = socket.accept().ok();
                    if c.is_none() {
                        thread::sleep(Duration::from_millis(20))
                    }
                    c
                })
                .expect("Expected model call")
                .0;
            conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut r = BufReader::new(&conn);
            let mut len = 0;
            loop {
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                if let Some(value) = line.to_lowercase().strip_prefix("content-length: ") {
                    len = value.trim().parse().unwrap()
                }
            }
            let mut body = vec![0; len];
            r.read_exact(&mut body).unwrap();
            requests.push(serde_json::from_slice(&body).unwrap());
            let data = response;
            write!(conn,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",data.len()).unwrap();
        }
        requests
    });
    Ok((url, handle))
}

#[test]
#[ignore = "requires a loopback socket"]
fn structured_outputs_success_strict_failure_and_explicit_fallback() -> Result<()> {
    let (dir, _) = workspace();
    let result = json!({
        "claims": [{"id":"c","text":"Alpha","source_ids":[],"evidence_ids":["e"],"subject":null,"predicate":null,"object":null,"confidence":0.8,"rationale":"source"}],
        "evidence": [{"id":"e","source_id":"","quote":"Alpha","page_number":1,"section":null,"source_mode":"native_text","confidence":0.9}],
        "entities": [],
        "relations": []
    });
    for (output, fallback, ok) in [
        (result.to_string(), false, true),
        ("bad".into(), false, false),
        ("bad".into(), true, true),
    ] {
        let (url, handle) = server(vec!["# Wiki".into(), output])?;
        let out = cli(dir.path())
            .env("OPENAI_API_KEY", "fake")
            .env("OPENAI_BASE_URL", url)
            .env("LLM_KG_PROVIDER", "openai")
            .env("LLM_KG_OPENAI_FALLBACK_TO_MOCK", fallback.to_string())
            .args(["--json", "ingest"])
            .arg(dir.path().join("housing.md"))
            .output()?;
        assert_eq!(
            out.status.success(),
            ok,
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let requests = handle.join().unwrap();
        assert_eq!(requests[1]["text"]["format"]["strict"], true);
        if ok {
            let r: IngestResult = serde_json::from_slice(&out.stdout)?;
            assert_eq!(r.wiki_page.content_md, "# Wiki");
            assert_eq!(
                r.claims[0].id,
                if fallback { "claim_a7e70a4d8a1c" } else { "c" }
            )
        } else {
            assert!(String::from_utf8(out.stderr)?.contains("structured extraction failed"))
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a loopback socket"]
fn vision_ocr_renders_png_and_records_provenance() -> Result<()> {
    let (dir, _) = workspace();
    let path = dir.path().join("scan.pdf");
    pdf(&path, "")?;
    let (url, handle) = server(vec![json!({"text":"Project Alpha requires Policy Beta.","regions":[{"text":"Project Alpha","bbox":[1,2,130,80]}]}).to_string()])?;
    let out = cli(dir.path())
        .env("OPENAI_API_KEY", "fake")
        .env("OPENAI_BASE_URL", url)
        .env("LLM_KG_PDF_PAGE_TIMEOUT_SECONDS", "0")
        .env("LLM_KG_OCR_PROVIDER", "openai")
        .args(["--json", "ingest"])
        .arg(&path)
        .output()?;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let r: IngestResult = serde_json::from_slice(&out.stdout)?;
    assert_eq!(r.evidence[0].source_mode, "ocr_text");
    assert_eq!(r.document.metadata["ocr_regions"][0]["page"], 1);
    assert!(r.evidence[0].matches_span(&r.document));
    assert_eq!(r.document.metadata["pdf_page_coverage"]["ocr_pages"], 1);
    let calls = handle.join().unwrap();
    assert!(
        calls[0]["input"][0]["content"][1]["image_url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,iVBOR")
    );
    Ok(())
}

#[test]
#[ignore = "requires a loopback socket"]
fn reranker_preserves_citations_and_rejects_unknown_ids() -> Result<()> {
    let (dir, s) = workspace();
    s.ingest_import_payload(Path::new("test.json"), &claw())?;
    let (url, handle) = raw_server(vec![
        json!({"results":[{"index":0,"relevance_score":0.99}]}).to_string(),
        json!({"results":[{"index":4,"relevance_score":0.99}]}).to_string(),
    ])?;
    let run = || {
        cli(dir.path())
            .env("LLM_KG_RERANK_URL", &url)
            .env("LLM_KG_RERANK_MODEL", "test")
            .args(["search", "appeal", "--mode", "global"])
            .output()
    };
    let result = run()?;
    let hits: Vec<QueryHit> = serde_json::from_slice(&result.stdout)?;
    assert_eq!(hits[0].evidence_ids, ["ev_demo"]);
    assert_eq!(hits[0].score, 0.99);
    assert!(!run()?.status.success());
    let requests = handle.join().unwrap();
    assert_eq!(requests[0]["documents"][0], hits[0].text);
    Ok(())
}
