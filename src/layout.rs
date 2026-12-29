//! Layout is supplementary. A page number or a model-provided bounding box
//! cannot by itself establish an exact quote.
use super::*;
static MARKER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^\[Page (\d+) \| ([a-z_]+)[^\]\n]*\]\n").unwrap());

pub fn ocr_page(raw: &str, page: u32) -> Result<(String, Vec<Value>)> {
    let trimmed = raw
        .trim()
        .trim_start_matches("```json")
        .trim_end_matches("```")
        .trim();
    if !trimmed.starts_with('{') {
        return Ok((raw.trim().into(), vec![]));
    }
    let data: Value = serde_json::from_str(trimmed)?;
    let text = data["text"].as_str().context("Missing OCR text")?;
    let mut regions = vec![];
    for r in data["regions"].as_array().into_iter().flatten() {
        let Ok([x, y, right, bottom]) = from_value::<[u32; 4]>(r["bbox"].clone()) else {
            continue;
        };
        let quote = string(&r["text"]);
        if x >= right
            || right > 1000
            || y >= bottom
            || bottom > 1000
            || quote.trim().is_empty()
            || !text.contains(quote)
        {
            continue;
        }
        let mut item = json!({"page":page,"bbox":[x,y,right,bottom],"text":quote,"kind":"region","origin":"ocr"});
        if let (Some(row), Some(col)) = (r["row"].as_u64(), r["column"].as_u64()) {
            item["row"] = json!(row);
            item["column"] = json!(col);
            item["kind"] = json!("cell");
        }
        regions.push(item);
    }
    Ok((text.trim().into(), regions))
}
pub fn annotate(doc: &mut Document) {
    let mut regions = vec![];
    let mut page = 1usize;
    let mut row = 0;
    let mut table = 0;
    for line in doc.content.lines() {
        if line.starts_with("[Page ") && doc.source_type == "pdf" {
            if let Some(n) = line.split_whitespace().nth(1).and_then(|n| n.parse().ok()) {
                page = n;
            }
            row = 0;
            continue;
        }
        let line = line.trim();
        let sep = if line.contains('\t') {
            '\t'
        } else if line.matches('|').count() >= 2 {
            '|'
        } else {
            row = 0;
            continue;
        };
        if line.chars().all(|c| "-: |".contains(c)) {
            continue;
        }
        if row == 0 {
            table += 1;
        }
        row += 1;
        for (col, text) in line.trim_matches('|').split(sep).enumerate() {
            let text = text.trim();
            if !text.is_empty() {
                regions.push(json!({"kind":"cell","page":page,"table":table,"row":row,"column":col+1,"text":text,"origin":"text"}));
            }
        }
    }
    if !regions.is_empty() {
        doc.metadata.insert("table_cells".into(), json!(regions));
    }
}

pub fn units(d: &Document) -> Vec<(u64, QueryHit)> {
    let mut out = vec![];
    let mut add = |page: u64, label: String, text: &str| {
        let mut hit = QueryHit::hit(
            "text_unit",
            &format!("{}:{}", d.id, out.len()),
            text,
            0.,
            vec![],
        );
        hit.title = Some(format!("{} · {label}", d.title));
        hit.path = Some(d.source_path.clone());
        out.push((page, hit));
    };
    if d.source_type == "pdf" {
        let markers: Vec<_> = MARKER.captures_iter(&d.content).collect();
        for (i, m) in markers.iter().enumerate() {
            if !matches!(&m[2], "native_text" | "ocr_text") {
                continue;
            }
            let start = m.get(0).unwrap().end();
            let end = markers
                .get(i + 1)
                .map_or(d.content.len(), |m| m.get(0).unwrap().start());
            let Ok(page) = m[1].parse() else { continue };
            add(
                page,
                format!("page {} ({})", &m[1], &m[2]),
                d.content[start..end].trim(),
            );
        }
    }
    for key in ["table_cells", "ocr_regions"] {
        for r in d
            .metadata
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let text = string(&r["text"]);
            if text.trim().is_empty() || !d.content.contains(text) {
                continue;
            }
            let mut label = format!("page {}", r["page"]);
            if let Some(row) = r["row"].as_u64() {
                label += &format!(
                    " table {} row {row} column {}",
                    r["table"].as_u64().unwrap_or(1),
                    r["column"]
                );
            }
            if r["bbox"].is_array() {
                label += &format!(" bbox {}", r["bbox"]);
            }
            if let Some(page) = r["page"].as_u64() {
                add(page, label, text);
            }
        }
    }
    out
}

pub fn bind(e: &mut Evidence, d: &Document) -> bool {
    if d.hash.is_empty()
        || e.source_id != d.id
        || e.quote.trim().is_empty()
        || e.source_content_hash
            .as_ref()
            .is_some_and(|s| !s.is_empty() && s != &d.hash)
    {
        return false;
    }
    let start = if e.quote_start.is_none() && e.quote_end.is_none() {
        let Some(pos) = d.content.find(&e.quote) else {
            return false;
        };
        let next = pos + e.quote.chars().next().unwrap().len_utf8();
        if d.content[next..].contains(&e.quote) {
            return false;
        }
        e.quote_start = Some(d.content[..pos].chars().count());
        e.quote_end = Some(e.quote_start.unwrap() + e.quote.chars().count());
        pos
    } else {
        if !e.matches_span(d) {
            return false;
        }
        let Some((pos, _)) = d.content.char_indices().nth(e.quote_start.unwrap()) else {
            return false;
        };
        pos
    };
    if d.source_type == "pdf" && d.metadata.contains_key("pdf_page_status") {
        let Some(marker) = MARKER.captures_iter(&d.content[..start]).last() else {
            return false;
        };
        let mode = &marker[2];
        let num = marker[1].parse::<usize>().ok();
        if !matches!(mode, "native_text" | "ocr_text")
            || MARKER.is_match(&e.quote)
            || e.page_number.is_some() && e.page_number != num
        {
            return false;
        }
        e.page_number = num;
        e.source_mode = mode.into();
    }
    e.source_content_hash = Some(d.hash.clone());
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ocr_bounds_and_text_must_match() -> Result<()> {
        let (text, regions) = ocr_page(
            r#"{"text":"Zoning R1","regions":[
          {"text":"R1","bbox":[1,2,500,600],"row":1,"column":2},
          {"text":"R2","bbox":[1,2,500,600]},
          {"text":"R1","bbox":[3,2,1,600]}]}"#,
            2,
        )?;
        assert_eq!(text, "Zoning R1");
        assert_eq!(regions.len(), 1);
        assert_eq!(regions[0]["kind"], "cell");
        assert_eq!(regions[0]["page"], 2);
        Ok(())
    }
}
