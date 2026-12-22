//! The library in one SQLite file (same schema as Kass 1.2). One process owns it: one connection behind a lock.
use std::path::Path;
use std::sync::Mutex;

use rusqlite::Connection;

use crate::ApiResult;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS tracks (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    artist TEXT NOT NULL,
    duration REAL NOT NULL,
    cover_url TEXT,
    favorite INTEGER NOT NULL DEFAULT 0,
    source TEXT NOT NULL DEFAULT 'upload',
    is_demo INTEGER NOT NULL DEFAULT 0,
    filename TEXT NOT NULL,
    sha256 TEXT NOT NULL UNIQUE,
    youtube_id TEXT UNIQUE,
    created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS playlists (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    cover_url TEXT,
    position INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS playlist_tracks (
    playlist_id TEXT NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    track_id TEXT NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    PRIMARY KEY (playlist_id, track_id)
);
CREATE TABLE IF NOT EXISTS listens (
    id INTEGER PRIMARY KEY,
    track_id TEXT NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    listened_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS listens_by_track ON listens(track_id, listened_at);
CREATE TABLE IF NOT EXISTS queue (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    track_ids_json TEXT NOT NULL DEFAULT '[]',
    current_track_id TEXT
);
CREATE TABLE IF NOT EXISTS import_jobs (
    id TEXT PRIMARY KEY,
    url TEXT NOT NULL,
    youtube_id TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'in_attesa',
    progress INTEGER NOT NULL DEFAULT 0,
    error TEXT,
    track_id TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS import_batches (
    id TEXT PRIMARY KEY,
    url TEXT NOT NULL,
    youtube_playlist_id TEXT NOT NULL,
    title TEXT NOT NULL DEFAULT 'Playlist YouTube',
    status TEXT NOT NULL DEFAULT 'in_attesa',
    progress INTEGER NOT NULL DEFAULT 0,
    error TEXT,
    playlist_id TEXT,
    discovered INTEGER NOT NULL DEFAULT 0,
    entries_json TEXT NOT NULL DEFAULT '[]',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
"#;

pub struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    pub fn open(path: &Path) -> rusqlite::Result<Store> {
        let conn = Connection::open(path)?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=10000;")?;
        conn.execute_batch(SCHEMA)?;
        Ok(Store { conn: Mutex::new(conn) })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        let c = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        if !c.is_autocommit() {
            let _ = c.execute_batch("ROLLBACK"); // left open by a panic in an earlier transaction
        }
        c
    }

    pub fn read<T>(&self, f: impl FnOnce(&Connection) -> ApiResult<T>) -> ApiResult<T> {
        f(&self.lock())
    }

    pub fn tx<T>(&self, f: impl FnOnce(&Connection) -> ApiResult<T>) -> ApiResult<T> {
        let c = self.lock();
        c.execute_batch("BEGIN IMMEDIATE")?;
        let result = f(&c).and_then(|v| c.execute_batch("COMMIT").map(|_| v).map_err(Into::into));
        if result.is_err() && !c.is_autocommit() {
            let _ = c.execute_batch("ROLLBACK"); // also after a failed COMMIT, so the next BEGIN works
        }
        result
    }
}
