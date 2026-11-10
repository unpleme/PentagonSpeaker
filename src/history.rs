use crate::settings::data_dir;
use rusqlite::{params, Connection};

pub struct Entry {
    pub id: i64,
    pub ts: String,
    pub text: String,
}

pub struct History {
    conn: Connection,
}

impl History {
    pub fn open() -> Result<Self, String> {
        let conn = Connection::open(data_dir().join("history.db")).map_err(|e| e.to_string())?;
        conn.execute(
            "CREATE TABLE IF NOT EXISTS entries (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts TEXT NOT NULL,
                text TEXT NOT NULL
            )",
            [],
        )
        .map_err(|e| e.to_string())?;
        Ok(Self { conn })
    }

    pub fn add(&self, text: &str) -> Result<(), String> {
        let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        self.conn
            .execute(
                "INSERT INTO entries (ts, text) VALUES (?1, ?2)",
                params![ts, text],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub fn list(&self, limit: u32) -> Result<Vec<Entry>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, ts, text FROM entries ORDER BY id DESC LIMIT ?1")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit], |row| {
                Ok(Entry {
                    id: row.get(0)?,
                    ts: row.get(1)?,
                    text: row.get(2)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    // Deletes entries older than the given number of hours; returns how many.
    pub fn purge_older_than(&self, hours: u32) -> Result<usize, String> {
        let cutoff = (chrono::Local::now() - chrono::Duration::hours(hours as i64))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        // Timestamps are stored in a format that sorts as text.
        self.conn
            .execute("DELETE FROM entries WHERE ts < ?1", params![cutoff])
            .map_err(|e| e.to_string())
    }

    pub fn delete(&self, id: i64) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM entries WHERE id = ?1", params![id])
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub fn clear(&self) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM entries", [])
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}
