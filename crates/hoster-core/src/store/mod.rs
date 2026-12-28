use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(
        "applied migration {version} ({name}) checksum mismatch: expected {expected}, found {actual}"
    )]
    MigrationTampered {
        version: i64,
        name: String,
        expected: String,
        actual: String,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct Migration {
    pub version: i64,
    pub name: &'static str,
    pub sql: &'static str,
}

pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "0001_initial",
        sql: include_str!("migrations/0001_initial.sql"),
    },
    Migration {
        version: 2,
        name: "0002_per_song_dsp",
        sql: include_str!("migrations/0002_per_song_dsp.sql"),
    },
    Migration {
        version: 3,
        name: "0003_indexes",
        sql: include_str!("migrations/0003_indexes.sql"),
    },
    Migration {
        version: 4,
        name: "0004_queue_snapshot_version",
        sql: include_str!("migrations/0004_queue_snapshot_version.sql"),
    },
    Migration {
        version: 5,
        name: "0005_connected_walkups",
        sql: include_str!("migrations/0005_connected_walkups.sql"),
    },
];

#[derive(Debug, Clone, PartialEq)]
pub struct TrackRecord {
    pub id: i64,
    pub root_id: Option<i64>,
    pub song_id: String,
    pub canonical_key: String,
    pub file_path: String,
    pub format: String,
    pub artist: String,
    pub title: String,
    pub genre: String,
    pub disc: String,
    pub brand: String,
    pub duration_ms: Option<i64>,
    pub integrated_lufs: Option<f64>,
    pub true_peak_dbtp: Option<f64>,
    pub lead_in_ms: Option<i64>,
    pub tail_out_ms: Option<i64>,
    pub mtime_ns: i64,
    pub file_size: i64,
    pub is_available: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NewTrack {
    pub root_id: Option<i64>,
    pub song_id: String,
    pub canonical_key: String,
    pub file_path: String,
    pub format: String,
    pub artist: String,
    pub title: String,
    pub genre: String,
    pub disc: String,
    pub brand: String,
    pub mtime_ns: i64,
    pub file_size: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LibraryRoot {
    pub id: i64,
    pub path: String,
    pub last_scanned_at: Option<String>,
    pub scan_status: String,
    pub track_count: i64,
}

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let conn = Connection::open(path)?;
        Self::initialize(conn, MIGRATIONS)
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        Self::initialize(conn, MIGRATIONS)
    }

    pub fn open_with_migrations(
        path: impl AsRef<Path>,
        migrations: &[Migration],
    ) -> Result<Self, StoreError> {
        let conn = Connection::open(path)?;
        Self::initialize(conn, migrations)
    }

    fn initialize(mut conn: Connection, migrations: &[Migration]) -> Result<Self, StoreError> {
        conn.pragma_update(None, "busy_timeout", 5_000)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        apply_migrations(&mut conn, migrations)?;
        Ok(Self { conn })
    }

    #[must_use]
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn conn_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    pub fn upsert_library_root(&self, path: &str) -> Result<i64, StoreError> {
        self.conn.execute(
            "INSERT INTO library_roots (path) VALUES (?1)
             ON CONFLICT(path) DO NOTHING",
            params![path],
        )?;
        let id: i64 = self.conn.query_row(
            "SELECT id FROM library_roots WHERE path = ?1",
            params![path],
            |row| row.get(0),
        )?;
        Ok(id)
    }

    pub fn list_library_roots(&self) -> Result<Vec<LibraryRoot>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, path, last_scanned_at, scan_status, track_count
             FROM library_roots ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(LibraryRoot {
                id: row.get(0)?,
                path: row.get(1)?,
                last_scanned_at: row.get(2)?,
                scan_status: row.get(3)?,
                track_count: row.get(4)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    fn execute_track_upsert(
        conn: &Connection,
        sql: &str,
        track: &NewTrack,
        available: bool,
    ) -> Result<(), StoreError> {
        conn.execute(
            sql,
            params![
                track.root_id,
                track.song_id,
                track.canonical_key,
                track.file_path,
                track.format,
                track.artist,
                track.title,
                track.genre,
                track.disc,
                track.brand,
                track.mtime_ns,
                track.file_size,
                available,
            ],
        )?;
        Ok(())
    }

    pub fn upsert_track(&self, track: &NewTrack) -> Result<i64, StoreError> {
        Self::execute_track_upsert(
            &self.conn,
            "INSERT INTO tracks (
                root_id, song_id, canonical_key, file_path, format,
                artist, title, genre, disc, brand, mtime_ns, file_size, is_available
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(file_path) DO UPDATE SET
                root_id = excluded.root_id, song_id = excluded.song_id,
                canonical_key = excluded.canonical_key, format = excluded.format,
                artist = excluded.artist, title = excluded.title, genre = excluded.genre,
                disc = excluded.disc, brand = excluded.brand,
                duration_ms = CASE WHEN tracks.mtime_ns != excluded.mtime_ns OR tracks.file_size != excluded.file_size THEN NULL ELSE tracks.duration_ms END,
                integrated_lufs = CASE WHEN tracks.mtime_ns != excluded.mtime_ns OR tracks.file_size != excluded.file_size THEN NULL ELSE tracks.integrated_lufs END,
                true_peak_dbtp = CASE WHEN tracks.mtime_ns != excluded.mtime_ns OR tracks.file_size != excluded.file_size THEN NULL ELSE tracks.true_peak_dbtp END,
                lead_in_ms = CASE WHEN tracks.mtime_ns != excluded.mtime_ns OR tracks.file_size != excluded.file_size THEN NULL ELSE tracks.lead_in_ms END,
                tail_out_ms = CASE WHEN tracks.mtime_ns != excluded.mtime_ns OR tracks.file_size != excluded.file_size THEN NULL ELSE tracks.tail_out_ms END,
                mtime_ns = excluded.mtime_ns, file_size = excluded.file_size, is_available = 1",
            track,
            true,
        )?;
        let id: i64 = self.conn.query_row(
            "SELECT id FROM tracks WHERE file_path = ?1",
            params![track.file_path],
            |row| row.get(0),
        )?;
        Ok(id)
    }

    pub fn upsert_tracks_batch(
        &mut self,
        tracks: &[(NewTrack, bool)],
        linked_songbook: &str,
    ) -> Result<usize, StoreError> {
        const SQL: &str = "INSERT INTO tracks (
                root_id, song_id, canonical_key, file_path, format,
                artist, title, genre, disc, brand, mtime_ns, file_size, is_available
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(file_path) DO UPDATE SET
                song_id = excluded.song_id, canonical_key = excluded.canonical_key,
                format = excluded.format, artist = excluded.artist, title = excluded.title,
                genre = excluded.genre, disc = excluded.disc, brand = excluded.brand,
                duration_ms = CASE WHEN (excluded.mtime_ns > 0 OR excluded.file_size > 0) AND (tracks.mtime_ns != excluded.mtime_ns OR tracks.file_size != excluded.file_size) THEN NULL ELSE tracks.duration_ms END,
                integrated_lufs = CASE WHEN (excluded.mtime_ns > 0 OR excluded.file_size > 0) AND (tracks.mtime_ns != excluded.mtime_ns OR tracks.file_size != excluded.file_size) THEN NULL ELSE tracks.integrated_lufs END,
                true_peak_dbtp = CASE WHEN (excluded.mtime_ns > 0 OR excluded.file_size > 0) AND (tracks.mtime_ns != excluded.mtime_ns OR tracks.file_size != excluded.file_size) THEN NULL ELSE tracks.true_peak_dbtp END,
                lead_in_ms = CASE WHEN (excluded.mtime_ns > 0 OR excluded.file_size > 0) AND (tracks.mtime_ns != excluded.mtime_ns OR tracks.file_size != excluded.file_size) THEN NULL ELSE tracks.lead_in_ms END,
                tail_out_ms = CASE WHEN (excluded.mtime_ns > 0 OR excluded.file_size > 0) AND (tracks.mtime_ns != excluded.mtime_ns OR tracks.file_size != excluded.file_size) THEN NULL ELSE tracks.tail_out_ms END,
                mtime_ns = CASE WHEN excluded.mtime_ns > 0 OR excluded.file_size > 0 THEN excluded.mtime_ns ELSE tracks.mtime_ns END,
                file_size = CASE WHEN excluded.mtime_ns > 0 OR excluded.file_size > 0 THEN excluded.file_size ELSE tracks.file_size END,
                is_available = CASE WHEN tracks.root_id IS NULL THEN excluded.is_available ELSE tracks.is_available END";
        let tx = self.conn.transaction()?;
        for (track, available) in tracks {
            Self::execute_track_upsert(&tx, SQL, track, *available)?;
        }
        tx.execute(
            "INSERT INTO settings (key, value_json) VALUES ('linked_songbook',
                json_set(?1, '$.last_synced_count', (SELECT COUNT(*) FROM tracks WHERE is_available = 1)))
             ON CONFLICT(key) DO UPDATE SET value_json = CASE WHEN json_valid(settings.value_json) THEN CASE
                    WHEN json_extract(settings.value_json, '$.songbook_id') = json_extract(?1, '$.songbook_id')
                         AND json_type(settings.value_json, '$.songbook_name') = 'text' THEN
                    json_set(excluded.value_json, '$.songbook_name', json_extract(settings.value_json, '$.songbook_name'))
                    ELSE excluded.value_json END ELSE excluded.value_json END",
            [linked_songbook],
        )?;
        tx.commit()?;
        Ok(tracks.len())
    }

    pub fn mark_track_unavailable(&self, file_path: &str) -> Result<usize, StoreError> {
        let changed = self.conn.execute(
            "UPDATE tracks SET is_available = 0 WHERE file_path = ?1",
            params![file_path],
        )?;
        Ok(changed)
    }

    pub fn delete_track(&self, track_id: i64) -> Result<usize, StoreError> {
        let deleted = self
            .conn
            .execute("DELETE FROM tracks WHERE id = ?1", params![track_id])?;
        Ok(deleted)
    }

    pub fn refresh_library_root_track_count(&self, root_id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE library_roots
             SET track_count = (SELECT COUNT(*) FROM tracks WHERE root_id = ?1 AND is_available = 1)
             WHERE id = ?1",
            params![root_id],
        )?;
        Ok(())
    }

    pub fn list_tracks(&self) -> Result<Vec<TrackRecord>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, root_id, song_id, canonical_key, file_path, format,
                    artist, title, genre, disc, brand, duration_ms,
                    integrated_lufs, true_peak_dbtp, lead_in_ms, tail_out_ms,
                    mtime_ns, file_size, is_available
             FROM tracks ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], map_track_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn get_track_by_id(&self, track_id: i64) -> Result<Option<TrackRecord>, StoreError> {
        self.conn
            .query_row(
                "SELECT id, root_id, song_id, canonical_key, file_path, format,
                        artist, title, genre, disc, brand, duration_ms,
                        integrated_lufs, true_peak_dbtp, lead_in_ms, tail_out_ms,
                        mtime_ns, file_size, is_available
                 FROM tracks WHERE id = ?1",
                params![track_id],
                map_track_row,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn get_available_track_by_song_id(
        &self,
        song_id: &str,
    ) -> Result<Option<TrackRecord>, StoreError> {
        self.conn
            .query_row(
                "SELECT id, root_id, song_id, canonical_key, file_path, format,
                        artist, title, genre, disc, brand, duration_ms,
                        integrated_lufs, true_peak_dbtp, lead_in_ms, tail_out_ms,
                        mtime_ns, file_size, is_available
                 FROM tracks
                 WHERE song_id = ?1 AND is_available = 1
                 ORDER BY id ASC LIMIT 1",
                params![song_id],
                map_track_row,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn list_available_tracks_by_canonical_key(
        &self,
        canonical_key: &str,
    ) -> Result<Vec<TrackRecord>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, root_id, song_id, canonical_key, file_path, format,
                    artist, title, genre, disc, brand, duration_ms,
                    integrated_lufs, true_peak_dbtp, lead_in_ms, tail_out_ms,
                    mtime_ns, file_size, is_available
             FROM tracks
             WHERE canonical_key = ?1 AND is_available = 1
             ORDER BY brand ASC, disc ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![canonical_key], map_track_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn count_available_tracks(&self) -> Result<usize, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM tracks WHERE is_available = 1",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn set_brand_preferences(&mut self, brands: &[String]) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM brand_preferences", [])?;
        let mut seen = std::collections::HashSet::new();
        let mut priority = 0i64;
        for brand in brands {
            let trimmed = brand.trim();
            if trimmed.is_empty() || !seen.insert(trimmed.to_ascii_lowercase()) {
                continue;
            }
            tx.execute(
                "INSERT OR IGNORE INTO brand_preferences (brand, priority) VALUES (?1, ?2)",
                params![trimmed, priority],
            )?;
            priority += 1;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn list_brand_preferences(&self) -> Result<Vec<String>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT brand FROM brand_preferences ORDER BY priority ASC")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn set_setting(&self, key: &str, value_json: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO settings (key, value_json) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
            params![key, value_json],
        )?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, StoreError> {
        self.conn
            .query_row(
                "SELECT value_json FROM settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn delete_setting(&self, key: &str) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM settings WHERE key = ?1", params![key])?;
        Ok(())
    }

    pub fn update_track_analysis(
        &self,
        track_id: i64,
        duration_ms: u64,
        integrated_lufs: f64,
        true_peak_dbtp: f64,
        lead_in_ms: u64,
        tail_out_ms: u64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE tracks
             SET duration_ms = ?1, integrated_lufs = ?2, true_peak_dbtp = ?3,
                 lead_in_ms = ?4, tail_out_ms = ?5
             WHERE id = ?6",
            params![
                duration_ms as i64,
                integrated_lufs,
                true_peak_dbtp,
                lead_in_ms as i64,
                tail_out_ms as i64,
                track_id,
            ],
        )?;
        Ok(())
    }

    pub fn save_vibe_source(
        &self,
        folder_path: &str,
        shuffle: bool,
        cursor_idx: usize,
    ) -> Result<i64, StoreError> {
        let name = Path::new(folder_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Vibe Folder");
        self.conn.execute(
            "INSERT INTO vibe_sources (name, path, is_shuffle, cursor_idx)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(path) DO UPDATE SET
                is_shuffle = excluded.is_shuffle,
                cursor_idx = excluded.cursor_idx",
            params![name, folder_path, i64::from(shuffle), cursor_idx as i64],
        )?;
        let id: i64 = self.conn.query_row(
            "SELECT id FROM vibe_sources WHERE path = ?1",
            params![folder_path],
            |row| row.get(0),
        )?;
        Ok(id)
    }

    pub fn update_vibe_cursor(
        &self,
        folder_path: &str,
        cursor_idx: usize,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE vibe_sources SET cursor_idx = ?1 WHERE path = ?2",
            params![cursor_idx as i64, folder_path],
        )?;
        Ok(())
    }

    pub fn load_latest_vibe_source(&self) -> Result<Option<(String, bool, usize)>, StoreError> {
        self.conn
            .query_row(
                "SELECT path, is_shuffle, cursor_idx FROM vibe_sources ORDER BY id DESC LIMIT 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)? != 0,
                        row.get::<_, i64>(2)?.max(0) as usize,
                    ))
                },
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn remove_library_root(&mut self, root_id: i64) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM tracks WHERE root_id = ?1", params![root_id])?;
        tx.execute("DELETE FROM library_roots WHERE id = ?1", params![root_id])?;
        tx.commit()?;
        Ok(())
    }
}

fn map_track_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TrackRecord> {
    Ok(TrackRecord {
        id: row.get(0)?,
        root_id: row.get(1)?,
        song_id: row.get(2)?,
        canonical_key: row.get(3)?,
        file_path: row.get(4)?,
        format: row.get(5)?,
        artist: row.get(6)?,
        title: row.get(7)?,
        genre: row.get(8)?,
        disc: row.get(9)?,
        brand: row.get(10)?,
        duration_ms: row.get(11)?,
        integrated_lufs: row.get(12)?,
        true_peak_dbtp: row.get(13)?,
        lead_in_ms: row.get(14)?,
        tail_out_ms: row.get(15)?,
        mtime_ns: row.get(16)?,
        file_size: row.get(17)?,
        is_available: row.get::<_, i64>(18)? != 0,
    })
}

fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    hex::encode(hasher.finalize())
}

fn unix_epoch_secs_str() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    secs.to_string()
}

fn apply_migrations(conn: &mut Connection, migrations: &[Migration]) -> Result<(), StoreError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version    INTEGER PRIMARY KEY,
            name       TEXT NOT NULL,
            sha256     TEXT NOT NULL,
            applied_at TEXT NOT NULL
        );",
    )?;

    for migration in migrations {
        let actual_hash = sha256_hex(migration.sql);
        let existing: Option<(String, String)> = tx
            .query_row(
                "SELECT name, sha256 FROM schema_migrations WHERE version = ?1",
                params![migration.version],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;

        if let Some((applied_name, expected_hash)) = existing {
            if expected_hash != actual_hash {
                return Err(StoreError::MigrationTampered {
                    version: migration.version,
                    name: applied_name,
                    expected: expected_hash,
                    actual: actual_hash,
                });
            }
            continue;
        }

        tx.execute_batch(migration.sql)?;
        tx.execute(
            "INSERT INTO schema_migrations (version, name, sha256, applied_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                migration.version,
                migration.name,
                actual_hash,
                unix_epoch_secs_str(),
            ],
        )?;
    }

    tx.commit()?;
    Ok(())
}
