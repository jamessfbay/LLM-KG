//! Local visual similarity via spatial color pooling and RGB histograms.
use super::*;
use image::{ImageReader, Limits, imageops::FilterType};
use rusqlite::{Connection, params};
fn db(store: &Store) -> Result<Connection> {
    let db = ledger::open(&store.0.join("graph_store/images.sqlite3"))?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS rgb_v1(id TEXT PRIMARY KEY,name TEXT NOT NULL,embedding TEXT NOT NULL)")?;
    Ok(db)
}
fn encode(path: &Path) -> Result<(String, Vec<f32>)> {
    use std::io::{Cursor, Read};
    const MAX: u64 = 32 * 1024 * 1024;
    let mut bytes = vec![];
    fs::File::open(path)?
        .take(MAX + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX, "Image exceeds 32 MiB");
    let mut reader = ImageReader::new(Cursor::new(&bytes)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 << 20);
    reader.limits(limits);
    let pixels = reader
        .decode()?
        .resize_exact(32, 32, FilterType::Triangle)
        .to_rgba8();
    let mut features = vec![0f32; 8 * 8 * 3 + 24];
    for (x, y, p) in pixels.enumerate_pixels() {
        let block = ((y / 4) * 8 + x / 4) as usize;
        for i in 0..3 {
            let value = 255 - ((255 - p[i]) as u16 * p[3] as u16 / 255) as u8;
            features[block * 3 + i] += value as f32 / (255. * 16.);
            features[192 + i * 8 + (value / 32) as usize] += 1. / 256.;
        }
    }
    Ok((sha256(bytes), features))
}
impl Store {
    pub fn image_add(&self, path: &Path) -> Result<String> {
        let (id, v) = encode(path)?;
        db(self)?.execute(
            "INSERT OR REPLACE INTO rgb_v1 VALUES(?,?,?)",
            params![id, path.to_string_lossy(), serde_json::to_string(&v)?],
        )?;
        Ok(id)
    }
    pub fn image_search(&self, path: &Path, k: usize) -> Result<Vec<Value>> {
        let (_, q) = encode(path)?;
        let db = db(self)?;
        let mut stmt = db.prepare("SELECT id,name,embedding FROM rgb_v1 ORDER BY id")?;
        let mut rows = stmt.query([])?;
        let mut meta: Vec<(String, String)> = vec![];
        let mut vectors = vec![];
        while let Some(r) = rows.next()? {
            meta.push((r.get(0)?, r.get(1)?));
            vectors.push(serde_json::from_str(r.get_ref(2)?.as_str()?)?);
        }
        if meta.is_empty() {
            return Ok(vec![]);
        }
        Ok(VectorIndex::new(vectors)?
            .nearest(&q, k)?
            .into_iter()
            .map(|(i, score)| json!({"id":meta[i].0,"path":meta[i].1,"score":score}))
            .collect())
    }
}
