use hoster_core::store::Store;
use tempfile::tempdir;

#[test]
fn w17_preview_audio_device_setting_persists_and_clears_across_restart() {
    let dir = tempdir().expect("tempdir");
    let db = dir.path().join("w17.sqlite");

    {
        let store = Store::open(&db).expect("open store");
        let json = serde_json::to_string("Built-in Headphones").expect("serialize");
        store
            .set_setting("preview_audio_device", &json)
            .expect("save preview device");
    }

    {
        let reopened = Store::open(&db).expect("reopen store");
        let saved = reopened
            .get_setting("preview_audio_device")
            .expect("read setting")
            .and_then(|v| serde_json::from_str::<String>(&v).ok());
        assert_eq!(saved.as_deref(), Some("Built-in Headphones"));

        reopened
            .delete_setting("preview_audio_device")
            .expect("clear preview device");
    }

    let reopened2 = Store::open(&db).expect("reopen store again");
    assert_eq!(
        reopened2
            .get_setting("preview_audio_device")
            .expect("read cleared"),
        None
    );
}
