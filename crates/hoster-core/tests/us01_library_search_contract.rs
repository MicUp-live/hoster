use std::fs;
use std::time::Instant;

use hoster_core::library::identity::{canonical_key, compute_song_id};
use hoster_core::library::scanner::{WatchEvent, apply_watch_event, scan_root};
use hoster_core::library::search::SearchIndex;
use hoster_core::store::{Store, TrackRecord};
use tempfile::tempdir;

#[test]
fn us01_scanner_indexes_roots_groups_duplicates_and_marks_missing_unavailable() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();

    let f1 = root.join("SC8812-04 - Queen - Bohemian Rhapsody.zip");
    let f2 = root.join("SF120-01 - Queen - Bohemian Rhapsody.zip");
    let f3 = root.join("Toto - Africa [Zoom].mp4");
    let cdg = root.join("CB9012-03 - Journey - Don't Stop Believin'.cdg");
    let mp3 = root.join("CB9012-03 - Journey - Don't Stop Believin'.mp3");

    for path in [&f1, &f2, &f3, &cdg, &mp3] {
        fs::write(path, b"synthetic-karaoke-payload").expect("write media stub");
    }

    let mut store = Store::open_in_memory().expect("open store");
    let first_scan = scan_root(&mut store, root).expect("first scan");
    // 4 logical tracks: 2 zips + 1 mp4 + 1 cdg/mp3 pair (mp3 not double-counted).
    assert_eq!(first_scan.discovered, 4);
    assert_eq!(first_scan.indexed, 4);
    assert_eq!(first_scan.marked_unavailable, 0);

    // Second scan with no filesystem changes skips all 4 unchanged files.
    let second_scan = scan_root(&mut store, root).expect("second scan");
    assert_eq!(second_scan.discovered, 4);
    assert_eq!(second_scan.indexed, 0);
    assert_eq!(second_scan.skipped_unchanged, 4);

    // Delete Sunfly version and rescan: must mark unavailable without deleting row.
    fs::remove_file(&f2).expect("remove file");
    let third_scan = scan_root(&mut store, root).expect("third scan");
    assert_eq!(third_scan.marked_unavailable, 1);

    let tracks = store.list_tracks().expect("list tracks");
    assert_eq!(tracks.len(), 4);
    let sf_track = tracks
        .iter()
        .find(|t| t.brand == "Sunfly")
        .expect("sunfly row preserved");
    assert!(!sf_track.is_available);

    // Incremental watch event marks a removed track unavailable immediately.
    let f3_canon = f3.canonicalize().expect("canonicalize f3");
    let changed = apply_watch_event(&store, first_scan.root_id, &WatchEvent::Removed(f3_canon))
        .expect("apply watch remove");
    assert!(changed);
    let toto = store
        .list_tracks()
        .expect("list tracks")
        .into_iter()
        .find(|t| t.artist == "Toto")
        .expect("toto row preserved");
    assert!(!toto.is_available);
}

#[test]
fn us01_100k_library_search_meets_50ms_latency_typo_grouping_and_brand_order() {
    let mut records = Vec::with_capacity(100_004);
    let brands = ["Sound Choice", "Sunfly", "Chartbuster", "Zoom", "KaraFun"];

    // 100,000 synthetic background tracks
    for i in 0..100_000i64 {
        let artist = format!("Artist{:04}", i % 4_000);
        let title = format!("Track Title {:05}", i);
        let brand = brands[(i as usize) % brands.len()];
        let disc = format!("SC{:04}-{:02}", (i % 9000) + 1000, (i % 18) + 1);
        records.push(TrackRecord {
            id: i + 1,
            root_id: Some(1),
            song_id: format!("trk_{:024x}", i + 1),
            canonical_key: format!("artist{:04}:::track title {:05}", i % 4_000, i),
            file_path: format!("/lib/{disc} - {artist} - {title}.zip"),
            format: "cdg_zip".to_string(),
            artist,
            title,
            genre: String::new(),
            disc,
            brand: brand.to_string(),
            duration_ms: None,
            integrated_lufs: None,
            true_peak_dbtp: None,
            lead_in_ms: None,
            tail_out_ms: None,
            mtime_ns: 0,
            file_size: 1024,
            is_available: true,
            is_hidden: false,
        });
    }

    // Add 3 versions of Queen - Bohemian Rhapsody across different brands (plus 1 unavailable)
    for (offset, (disc, brand, avail)) in [
        ("SF120-01", "Sunfly", true),
        ("KV-9901", "Karaoke Version", true),
        ("SC8812-04", "Sound Choice", true),
        ("CB1001-01", "Chartbuster", false),
    ]
    .into_iter()
    .enumerate()
    {
        records.push(TrackRecord {
            id: 200_000 + offset as i64,
            root_id: Some(1),
            song_id: compute_song_id("Queen", "Bohemian Rhapsody", "Rock", disc, "", brand),
            canonical_key: canonical_key("Queen", "Bohemian Rhapsody"),
            file_path: format!("/lib/{disc} - Queen - Bohemian Rhapsody.zip"),
            format: "cdg_zip".to_string(),
            artist: "Queen".to_string(),
            title: "Bohemian Rhapsody".to_string(),
            genre: "Rock".to_string(),
            disc: disc.to_string(),
            brand: brand.to_string(),
            duration_ms: None,
            integrated_lufs: None,
            true_peak_dbtp: None,
            lead_in_ms: None,
            tail_out_ms: None,
            mtime_ns: 0,
            file_size: 2048,
            is_available: avail,
            is_hidden: false,
        });
    }

    let prefs = vec![
        "Sound Choice".to_string(),
        "Karaoke Version".to_string(),
        "Sunfly".to_string(),
    ];
    let index = SearchIndex::build(records, &prefs);
    assert_eq!(index.track_count(), 100_004);

    // 1. Typo-tolerant query ("bohemain qeen") must find grouped Queen track in < 50ms
    let start = Instant::now();
    let results = index.search("bohemain qeen", 20);
    let elapsed = start.elapsed();
    assert!(
        elapsed.as_millis() < 50,
        "100k typo search took {}ms (budget: < 50ms)",
        elapsed.as_millis()
    );
    assert_eq!(results.len(), 1);
    let group = &results[0];
    assert_eq!(group.artist, "Queen");
    assert_eq!(group.title, "Bohemian Rhapsody");
    assert_eq!(group.renditions.len(), 4);

    // Brand preference ordering: Sound Choice -> Karaoke Version -> Sunfly -> unavailable Chartbuster
    let ordered_brands: Vec<(&str, bool)> = group
        .renditions
        .iter()
        .map(|r| (r.brand.as_str(), r.is_available))
        .collect();
    assert_eq!(
        ordered_brands,
        vec![
            ("Sound Choice", true),
            ("Karaoke Version", true),
            ("Sunfly", true),
            ("Chartbuster", false),
        ]
    );

    // 2. Disc code prefix query must also finish in < 50ms
    let disc_start = Instant::now();
    let disc_hits = index.search("SC8812", 10);
    let disc_elapsed = disc_start.elapsed();
    assert!(
        disc_elapsed.as_millis() < 50,
        "100k disc search took {}ms (budget: < 50ms)",
        disc_elapsed.as_millis()
    );
    assert!(disc_hits.iter().any(|g| g.title == "Bohemian Rhapsody"));

    // 3. First-character typo ("ueen") must still match Queen in < 50ms
    let typo_start = Instant::now();
    let typo_hits = index.search("ueen bohemian", 10);
    let typo_elapsed = typo_start.elapsed();
    assert!(
        typo_elapsed.as_millis() < 50,
        "100k first-char typo search took {}ms (budget: < 50ms)",
        typo_elapsed.as_millis()
    );
    assert_eq!(typo_hits.len(), 1);
    assert_eq!(typo_hits[0].artist, "Queen");

    // 4. Common-token query matching 100k tracks must still return top 20 in < 50ms
    let common_start = Instant::now();
    let common_hits = index.search("track", 20);
    let common_elapsed = common_start.elapsed();
    assert!(
        common_elapsed.as_millis() < 50,
        "100k common-token search took {}ms (budget: < 50ms)",
        common_elapsed.as_millis()
    );
    assert_eq!(common_hits.len(), 20);
}
