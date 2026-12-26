use hoster_core::store::{MIGRATIONS, Migration, NewTrack, Store, StoreError};
use tempfile::tempdir;

#[test]
fn hc07_store_enables_wal_foreign_keys_and_is_idempotent() {
    let dir = tempdir().expect("create tempdir");
    let db_path = dir.path().join("hoster.db");

    {
        let store = Store::open(&db_path).expect("open store first time");
        let journal_mode: String = store
            .conn()
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .expect("query journal_mode");
        assert_eq!(journal_mode.to_ascii_lowercase(), "wal");

        let foreign_keys: i64 = store
            .conn()
            .pragma_query_value(None, "foreign_keys", |row| row.get(0))
            .expect("query foreign_keys");
        assert_eq!(foreign_keys, 1);

        let synchronous: i64 = store
            .conn()
            .pragma_query_value(None, "synchronous", |row| row.get(0))
            .expect("query synchronous");
        assert_eq!(synchronous, 1, "synchronous must be NORMAL (1)");

        let busy_timeout: i64 = store
            .conn()
            .pragma_query_value(None, "busy_timeout", |row| row.get(0))
            .expect("query busy_timeout");
        assert!(busy_timeout >= 5_000, "busy_timeout must be configured");

        let root_id = store
            .upsert_library_root("/karaoke/main")
            .expect("insert root");
        store
            .upsert_track(&NewTrack {
                root_id: Some(root_id),
                song_id: "trk_0123456789abcdef01234567".to_string(),
                canonical_key: "queen:::bohemian rhapsody".to_string(),
                file_path: "/karaoke/main/SC8812-04 - Queen - Bohemian Rhapsody.zip".to_string(),
                format: "cdg_zip".to_string(),
                artist: "Queen".to_string(),
                title: "Bohemian Rhapsody".to_string(),
                genre: "Rock".to_string(),
                disc: "SC8812-04".to_string(),
                brand: "Sound Choice".to_string(),
                mtime_ns: 1_700_000_000,
                file_size: 4_200_000,
            })
            .expect("insert track");
    }

    // Reopening must be idempotent and preserve data.
    let reopened = Store::open(&db_path).expect("reopen store");
    let tracks = reopened.list_tracks().expect("list tracks");
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].artist, "Queen");
    assert!(tracks[0].is_available);

    // Foreign key enforcement must reject orphan queue_items.
    let fk_err = reopened.conn().execute(
        "INSERT INTO queue_items (show_id, singer_name, song_title, song_artist, status, created_at, updated_at)
         VALUES (999999, 'Alice', 'Song', 'Artist', 'accepted', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        [],
    );
    assert!(
        fk_err.is_err(),
        "foreign key constraint must reject orphan show_id"
    );
}

#[test]
fn hc07_store_fails_fast_when_applied_migration_is_tampered() {
    let dir = tempdir().expect("create tempdir");
    let db_path = dir.path().join("tamper.db");

    Store::open(&db_path).expect("initial migration");

    let tampered = [Migration {
        version: MIGRATIONS[0].version,
        name: MIGRATIONS[0].name,
        sql: "-- altered SQL body\nCREATE TABLE IF NOT EXISTS evil (id INTEGER);",
    }];

    let err = Store::open_with_migrations(&db_path, &tampered)
        .err()
        .expect("must reject altered migration");
    assert!(matches!(
        err,
        StoreError::MigrationTampered { version: 1, .. }
    ));
}
