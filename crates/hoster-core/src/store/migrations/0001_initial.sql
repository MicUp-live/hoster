-- Initial schema for micup.live/hoster (HC07, HC10)

CREATE TABLE IF NOT EXISTS library_roots (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    path            TEXT NOT NULL UNIQUE,
    last_scanned_at TEXT,
    scan_status     TEXT NOT NULL DEFAULT 'idle',
    track_count     INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS tracks (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    root_id         INTEGER REFERENCES library_roots(id) ON DELETE CASCADE,
    song_id         TEXT NOT NULL,
    canonical_key   TEXT NOT NULL,
    file_path       TEXT NOT NULL UNIQUE,
    format          TEXT NOT NULL,
    artist          TEXT NOT NULL,
    title           TEXT NOT NULL,
    genre           TEXT NOT NULL DEFAULT '',
    disc            TEXT NOT NULL DEFAULT '',
    brand           TEXT NOT NULL DEFAULT '',
    duration_ms     INTEGER,
    integrated_lufs REAL,
    true_peak_dbtp  REAL,
    lead_in_ms      INTEGER,
    tail_out_ms     INTEGER,
    mtime_ns        INTEGER NOT NULL DEFAULT 0,
    file_size       INTEGER NOT NULL DEFAULT 0,
    is_available    INTEGER NOT NULL DEFAULT 1
);

CREATE INDEX IF NOT EXISTS idx_tracks_song_id ON tracks(song_id);
CREATE INDEX IF NOT EXISTS idx_tracks_canonical_key ON tracks(canonical_key);
CREATE INDEX IF NOT EXISTS idx_tracks_available ON tracks(is_available);

CREATE TABLE IF NOT EXISTS brand_preferences (
    brand           TEXT PRIMARY KEY,
    priority        INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS shows (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    mode              TEXT NOT NULL CHECK (mode IN ('offline', 'connected')),
    cloud_event_id    TEXT,
    cloud_songbook_id TEXT,
    join_code         TEXT,
    venue_name        TEXT NOT NULL DEFAULT '',
    name              TEXT NOT NULL,
    status            TEXT NOT NULL DEFAULT 'active',
    rotation_mode     TEXT NOT NULL DEFAULT 'manual',
    queue_version     INTEGER NOT NULL DEFAULT 0,
    current_round     INTEGER NOT NULL DEFAULT 1,
    announcement      TEXT NOT NULL DEFAULT '',
    created_at        TEXT NOT NULL,
    updated_at        TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS queue_items (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    show_id          INTEGER NOT NULL REFERENCES shows(id) ON DELETE CASCADE,
    cloud_request_id TEXT,
    singer_name      TEXT NOT NULL,
    track_id         INTEGER REFERENCES tracks(id) ON DELETE SET NULL,
    song_id          TEXT NOT NULL DEFAULT '',
    song_title       TEXT NOT NULL,
    song_artist      TEXT NOT NULL,
    is_write_in      INTEGER NOT NULL DEFAULT 0,
    video_url        TEXT NOT NULL DEFAULT '',
    key_change       INTEGER NOT NULL DEFAULT 0,
    notes            TEXT NOT NULL DEFAULT '',
    decline_reason   TEXT NOT NULL DEFAULT '',
    played_disc      TEXT NOT NULL DEFAULT '',
    played_brand     TEXT NOT NULL DEFAULT '',
    status           TEXT NOT NULL,
    local_rank       INTEGER NOT NULL DEFAULT 0,
    round            INTEGER NOT NULL DEFAULT 1,
    singer_turn      INTEGER NOT NULL DEFAULT 1,
    created_at       TEXT NOT NULL,
    updated_at       TEXT NOT NULL,
    performed_at     TEXT
);

CREATE INDEX IF NOT EXISTS idx_queue_items_show_status ON queue_items(show_id, status, local_rank);

CREATE TABLE IF NOT EXISTS sync_outbox (
    seq                    INTEGER PRIMARY KEY AUTOINCREMENT,
    show_id                INTEGER NOT NULL REFERENCES shows(id) ON DELETE CASCADE,
    idempotency_key        TEXT NOT NULL UNIQUE,
    op_kind                TEXT NOT NULL,
    target_cloud_id        TEXT,
    expected_queue_version INTEGER NOT NULL,
    payload_json           TEXT NOT NULL,
    performed_at           TEXT,
    attempts               INTEGER NOT NULL DEFAULT 0,
    conflict_json          TEXT,
    created_at             TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS vibe_sources (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT NOT NULL,
    path       TEXT NOT NULL UNIQUE,
    is_shuffle INTEGER NOT NULL DEFAULT 1,
    cursor_idx INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS vibe_tracks (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    source_id       INTEGER NOT NULL REFERENCES vibe_sources(id) ON DELETE CASCADE,
    file_path       TEXT NOT NULL UNIQUE,
    title           TEXT NOT NULL DEFAULT '',
    artist          TEXT NOT NULL DEFAULT '',
    duration_ms     INTEGER,
    integrated_lufs REAL,
    true_peak_dbtp  REAL,
    position        INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS settings (
    key        TEXT PRIMARY KEY,
    value_json TEXT NOT NULL
);
