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
    Migration {
        version: 6,
        name: "0006_track_visibility",
        sql: include_str!("migrations/0006_track_visibility.sql"),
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
    pub is_hidden: bool,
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
