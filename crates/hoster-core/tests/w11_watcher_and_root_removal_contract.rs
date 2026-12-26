use std::fs;

use hoster_core::library::scanner::{WatchEvent, apply_watch_event, scan_root};
use hoster_core::library::search::SearchIndex;
use hoster_core::store::Store;
use tempfile::tempdir;

#[test]
fn w11_incremental_watch_events_and_root_removal_update_search_index() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("karaoke");
    fs::create_dir_all(&root).unwrap();

    let track1 = root.join("SC8812-04 - Queen - Bohemian Rhapsody.zip");
    fs::write(&track1, b"fake-zip").unwrap();

    let mut store = Store::open_in_memory().unwrap();
    let report = scan_root(&mut store, &root).unwrap();
    assert_eq!(report.indexed, 1);

    // Simulate incremental watch event for a newly added file.
    let track2 = root.join("CB5001-02 - Journey - Dont Stop Believin.zip");
    fs::write(&track2, b"fake-zip-2").unwrap();
    let mutated =
        apply_watch_event(&store, report.root_id, &WatchEvent::Changed(track2.clone())).unwrap();
    assert!(mutated);

    let index = SearchIndex::build(store.list_tracks().unwrap(), &[]);
    assert_eq!(index.search("journey", 10).len(), 1);
    assert_eq!(index.search("queen", 10).len(), 1);

    // Simulate file removal watch event -> marked unavailable, excluded from search.
    fs::remove_file(&track2).unwrap();
    let removed = apply_watch_event(&store, report.root_id, &WatchEvent::Removed(track2)).unwrap();
    assert!(removed);
    let index_after_rm = SearchIndex::build(store.list_tracks().unwrap(), &[]);
    let journey_hits = index_after_rm.search("journey", 10);
    assert_eq!(journey_hits.len(), 1);
    assert!(!journey_hits[0].renditions[0].is_available);

    // Removing the library root removes its tracks cleanly.
    store.remove_library_root(report.root_id).unwrap();
    assert!(store.list_library_roots().unwrap().is_empty());
    assert!(store.list_tracks().unwrap().is_empty());
}
