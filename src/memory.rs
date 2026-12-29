//! Agent observations and derived advice never enter the fact store.
use super::*;
use rusqlite::{Connection, params};
fn open(store: &Store, agent: &str) -> Result<Connection> {
    ensure!(
        !agent.trim().is_empty() && agent.len() <= 128,
        "Invalid agent"
    );
    let db = ledger::open(&store.0.join("graph_store/agents.sqlite3"))?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS memories(id TEXT PRIMARY KEY,agent TEXT NOT NULL,body TEXT NOT NULL,outcome TEXT NOT NULL,created TEXT NOT NULL);
    CREATE INDEX IF NOT EXISTS agent_memories ON memories(agent);
    CREATE TABLE IF NOT EXISTS reflections(agent TEXT PRIMARY KEY,body TEXT NOT NULL);")?;
    Ok(db)
}
#[derive(Serialize)]
pub struct Memory {
    pub id: String,
    pub text: String,
    pub outcome: String,
    pub created: String,
}
fn entries(db: &Connection, agent: &str) -> Result<Vec<Memory>> {
    let mut stmt = db.prepare(
        "SELECT id,body,outcome,created FROM memories WHERE agent=? ORDER BY rowid DESC",
    )?;
    Ok(stmt
        .query_map([agent], |r| {
            Ok(Memory {
                id: r.get(0)?,
                text: r.get(1)?,
                outcome: r.get(2)?,
                created: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}
fn reflect(db: &Connection, agent: &str) -> Result<()> {
    let rows = entries(db, agent)?;
    let mut concepts = BTreeMap::<_, Vec<&Memory>>::new();
    for row in &rows {
        for term in tokens(&row.text).into_iter().collect::<HashSet<_>>() {
            if term.len() >= 4
                && !matches!(
                    term.as_str(),
                    "with" | "that" | "this" | "from" | "were" | "have" | "when" | "then"
                )
            {
                concepts.entry(term).or_default().push(row);
            }
        }
    }
    let mut frequent: Vec<_> = concepts.into_iter().filter(|(_, v)| v.len() > 1).collect();
    frequent.sort_by_key(|(_, v)| std::cmp::Reverse(v.len()));
    let insights:Vec<_>=frequent.into_iter().take(20).map(|(topic,group)|{
        let count=|outcome:&str|group.iter().filter(|m|m.outcome==outcome).count();
        let wins=count("success");let losses=count("failure");
        let assessment=match (wins,losses){(0,0)=>"recurring observation",(_,0)=>"positive history",(0,_)=>"review failures",_=>"mixed results"};
        json!({"topic":topic,"assessment":assessment,"successes":wins,"failures":losses,"example":truncate(&group[0].text,240),"sources":group.iter().map(|m|&m.id).collect::<Vec<_>>()})
    }).collect();
    db.execute(
        "INSERT OR REPLACE INTO reflections VALUES(?,?)",
        params![agent, serde_json::to_string(&insights)?],
    )?;
    Ok(())
}
impl Store {
    pub fn remember(&self, agent: &str, text: &str, outcome: &str) -> Result<String> {
        ensure!(
            !text.trim().is_empty() && text.len() <= 65536,
            "Invalid observation"
        );
        ensure!(
            matches!(outcome, "success" | "failure" | "note"),
            "Invalid outcome"
        );
        let mut db = open(self, agent)?;
        let tx = db.transaction()?;
        let id = uuid::Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO memories VALUES(?,?,?,?,?)",
            params![id, agent, text, outcome, Utc::now().to_rfc3339()],
        )?;
        reflect(&tx, agent)?;
        tx.commit()?;
        Ok(id)
    }
    pub fn forget(&self, agent: &str, id: &str) -> Result<bool> {
        let mut db = open(self, agent)?;
        let tx = db.transaction()?;
        let deleted = tx.execute(
            "DELETE FROM memories WHERE agent=? AND id=?",
            params![agent, id],
        )? != 0;
        if deleted {
            reflect(&tx, agent)?;
        }
        tx.commit()?;
        Ok(deleted)
    }
    pub fn reflections(&self, agent: &str) -> Result<Value> {
        let db = open(self, agent)?;
        let body: String = db.query_row(
            "SELECT coalesce((SELECT body FROM reflections WHERE agent=?),'[]')",
            [agent],
            |r| r.get(0),
        )?;
        Ok(json!({"advisory":true,"patterns":serde_json::from_str::<Value>(&body)?}))
    }
    pub fn recall(&self, agent: &str, q: &str, k: usize) -> Result<Vec<Memory>> {
        let rows = entries(&open(self, agent)?, agent)?;
        let idx = PassageIndex::new(&rows.iter().map(|m| m.text.clone()).collect::<Vec<_>>());
        let mut rows: Vec<_> = rows.into_iter().map(Some).collect();
        Ok(idx
            .search(q, &[], k)
            .into_iter()
            .filter_map(|(i, _)| rows[i].take())
            .collect())
    }
}
