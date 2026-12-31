use std::path::Path;
use std::time::Duration;

use hoster_core::client::{
    CatalogImportManifest, CatalogImportTrack, ClientError, CloudEvent, CreateEventPayload,
    SecretToken, remap_location_prefix,
};
use hoster_core::library::identity::canonical_key;
use hoster_core::library::scanner::classify_media_format;
use hoster_core::queue::connected_ops::{
    connected_call_up_next, connected_complete_item, connected_triage_request,
};
use hoster_core::queue::outbox::{
    ConflictChoice, DrainOutcome, drain_outbox_once, resolve_outbox_conflict,
};
use hoster_core::queue::sync::{
    apply_connected_restart, attach_connected_show, poll_and_merge_cloud_queue,
    update_connected_show_policies,
};
use hoster_core::queue::types::ShowMode;
use hoster_core::queue::{call_to_stage, complete_item, get_show, recover_session};
use hoster_core::stage::{StageScene, StageVisualMode};
use hoster_core::store::NewTrack;
use serde_json::{Value, json};

use crate::BridgeState;

pub fn try_dispatch_cloud(
    st: &mut BridgeState,
    cmd: &str,
    args: &Value,
) -> Option<Result<Value, String>> {
    Some(match cmd {
        "save_pat" => {
            st.pat = Some(SecretToken::new(args["pat"].as_str().unwrap_or("")));
            Ok(Value::Null)
        }
        "clear_pat" => {
            st.pat = None;
            Ok(Value::Null)
        }
        "validate_pat_cmd" => match st.client() {
            Ok(client) => match client.list_events() {
                Ok(r) => Ok(json!({
                    "valid": true,
                    "status": "ok",
                    "message": format!("PAT verified ({} cloud event(s) accessible).", r.events.len())
                })),
                Err(ClientError::Unauthorized) => Ok(json!({
                    "valid": false,
                    "status": "unauthorized",
                    "message": "PAT rejected (401): token is expired or revoked."
                })),
                Err(ClientError::InsufficientScope {
                    required_scope,
                    detail,
                }) => Ok(json!({
                    "valid": false,
                    "status": "insufficient_scope",
                    "message": format!("PAT missing required scope `{required_scope}`: {detail}"),
                    "required_scope": required_scope
                })),
                Err(e) => {
                    Ok(json!({ "valid": false, "status": "error", "message": e.to_string() }))
                }
            },
            Err(e) => Err(e),
        },
        "list_cloud_events_cmd" => st
            .client()
            .and_then(|c| c.list_events().map_err(|e| e.to_string()))
            .map(|r| serde_json::to_value(r.events).unwrap()),
        "attach_cloud_event_cmd" => attach_event(st, args),
        "create_cloud_event_cmd" => create_event(st, args),
        "restart_cloud_event_cmd" => restart_event(st, args),
        "detach_show_cmd" => detach_show(st, args),
        "cloud_triage_request_cmd" => triage_request(st, args),
        "decline_queue_item_cmd" => decline_item(st, args),
        "get_cloud_show_settings_cmd" => get_show_settings(st, args),
        "update_cloud_show_settings_cmd" => update_show_settings(st, args),
        "set_track_visibility_cmd" => set_track_visibility(st, args),
        "link_songbook_cmd" => link_songbook(st, args),
        "unlink_songbook_cmd" => unlink_songbook(st),
        "resolve_queue_conflict_cmd" => resolve_conflict(st, args),
        "list_cloud_songbooks_cmd" => st
            .client()
            .and_then(|c| c.list_songbooks().map_err(|e| e.to_string()))
            .map(|r| serde_json::to_value(r.songbooks).unwrap()),
        "sync_songbook_upload_cmd" => sync_upload(st, args),
        "pull_songbook_cmd" => pull_songbook(st, args),
        "launch_external_video_cmd" => launch_external(st, args),
        "finish_external_video_cmd" => finish_external(st, args),
        "__sync_now" => sync_now(st),
        _ => return None,
    })
}

fn attach_event(st: &mut BridgeState, args: &Value) -> Result<Value, String> {
    let ev: CloudEvent =
        serde_json::from_value(args["event"].clone()).map_err(|e| e.to_string())?;
    let show = attach_connected_show(&st.store, &ev).map_err(|e| e.to_string())?;
    if let Ok(c) = st.client() {
        let _ = poll_and_merge_cloud_queue(&mut st.store, &c, show.id, true);
    }
    st.emit_projection();
    Ok(serde_json::to_value(show).unwrap())
}

fn create_event(st: &mut BridgeState, args: &Value) -> Result<Value, String> {
    let created = st
        .client()?
        .create_event(&CreateEventPayload {
            songbook_id: args["songbookId"].as_str().unwrap_or("").to_string(),
            name: args["name"].as_str().unwrap_or("").to_string(),
            venue_name: args["venueName"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        })
        .map_err(|e| e.to_string())?;
    let show = attach_connected_show(&st.store, &created).map_err(|e| e.to_string())?;
    st.emit_projection();
    Ok(serde_json::to_value(show).unwrap())
}

fn triage_request(st: &mut BridgeState, args: &Value) -> Result<Value, String> {
    let sid = args["showId"].as_i64().ok_or("missing showId")?;
    let iid = args["itemId"].as_i64().ok_or("missing itemId")?;
    let accept = args["accept"].as_bool().unwrap_or(true);
    let reason = args["declineReason"].as_str();
    let (it, _) = connected_triage_request(&mut st.store, sid, iid, accept, reason)
        .map_err(|e| e.to_string())?;
    if let Ok(c) = st.client() {
        let _ = drain_outbox_once(&mut st.store, &c, sid);
    }
    st.emit_projection();
    Ok(serde_json::to_value(it).unwrap())
}

fn resolve_conflict(st: &mut BridgeState, args: &Value) -> Result<Value, String> {
    let sid = args["showId"].as_i64().ok_or("missing showId")?;
    let seq = args["seq"].as_i64().ok_or("missing seq")?;
    let choice = match args["choice"].as_str().unwrap_or("") {
        "adopt_cloud" => ConflictChoice::AdoptCloudOrder,
        _ => ConflictChoice::ApplyLocalOrderAtCurrentVersion,
    };
    let c = st.client()?;
    resolve_outbox_conflict(&mut st.store, &c, sid, seq, choice).map_err(|e| e.to_string())?;
    st.emit_projection();
    Ok(Value::Null)
}

fn sync_upload(st: &mut BridgeState, args: &Value) -> Result<Value, String> {
    let sb_id = args["songbookId"].as_str().ok_or("missing songbookId")?;
    let prune = args["pruneMissing"].as_bool().unwrap_or(false);
    let songs: Vec<CatalogImportTrack> = st
        .store
        .list_tracks()
        .unwrap_or_default()
        .into_iter()
        .filter(|t| t.is_available)
        .map(|t| CatalogImportTrack {
            artist: t.artist,
            title: t.title,
            genre: t.genre,
            disc: t.disc,
            source: t.brand,
            location: t.file_path,
            is_available: if t.is_hidden { Some(false) } else { None },
        })
        .collect();
    let job = st
        .client()?
        .sync_songbook_catalog(
            sb_id,
            &CatalogImportManifest {
                prune_missing: prune,
                songs,
            },
            5,
            Duration::from_millis(50),
        )
        .map_err(|e| e.to_string())?;
    Ok(serde_json::to_value(job).unwrap())
}

fn pull_songbook(st: &mut BridgeState, args: &Value) -> Result<Value, String> {
    let sb_id = args["songbookId"].as_str().ok_or("missing songbookId")?;
    let rp = args["remotePrefix"].as_str().unwrap_or("");
    let lp = args["localPrefix"].as_str().unwrap_or("");
    let songs = st
        .client()?
        .list_songbook_songs(sb_id)
        .map_err(|e| e.to_string())?;
    let (mut imported, mut remapped) = (0usize, 0usize);
    for s in songs {
        let resolved = remap_location_prefix(s.location.trim(), rp, lp);
        if resolved != s.location.trim() {
            remapped += 1;
        }
        let fmt = classify_media_format(Path::new(&resolved)).unwrap_or("audio");
        if st
            .store
            .upsert_track(&NewTrack {
                root_id: None,
                song_id: s.id,
                canonical_key: canonical_key(&s.artist, &s.title),
                file_path: resolved,
                format: fmt.to_string(),
                artist: s.artist,
                title: s.title,
                genre: s.genre,
                disc: s.disc,
                brand: s.source,
                mtime_ns: 0,
                file_size: 0,
            })
            .is_ok()
        {
            imported += 1;
        }
    }
    st.rebuild_search();
    Ok(json!({ "imported": imported, "remapped": remapped }))
}

fn launch_external(st: &mut BridgeState, args: &Value) -> Result<Value, String> {
    if let (Some(sid), Some(iid)) = (args["showId"].as_i64(), args["itemId"].as_i64()) {
        let show = get_show(&st.store, sid).map_err(|e| e.to_string())?;
        if show.mode == ShowMode::Connected {
            connected_call_up_next(&mut st.store, sid, iid).map_err(|e| e.to_string())?;
        } else {
            call_to_stage(&mut st.store, sid, iid).map_err(|e| e.to_string())?;
        }
    }
    st.transport.scene = StageScene::Performance;
    st.transport.vibe_playing = false;
    st.visual_mode = StageVisualMode::Visualizer;
    st.emit_projection();
    Ok(Value::Null)
}

fn finish_external(st: &mut BridgeState, args: &Value) -> Result<Value, String> {
    if let (Some(sid), Some(iid)) = (args["showId"].as_i64(), args["itemId"].as_i64()) {
        let show = get_show(&st.store, sid).map_err(|e| e.to_string())?;
        if show.mode == ShowMode::Connected {
            connected_complete_item(&mut st.store, sid, iid, "", "").map_err(|e| e.to_string())?;
        } else {
            complete_item(&st.store, sid, iid, "", "").map_err(|e| e.to_string())?;
        }
    }
    st.transport.scene = StageScene::Idle;
    st.transport.vibe_playing = true;
    st.visual_mode = StageVisualMode::IdleBackdrop;
    st.emit_projection();
    Ok(Value::Null)
}

fn decline_item(st: &mut BridgeState, args: &Value) -> Result<Value, String> {
    let sid = args["showId"].as_i64().ok_or("missing showId")?;
    let iid = args["itemId"].as_i64().ok_or("missing itemId")?;
    let reason = args["declineReason"].as_str().unwrap_or("");
    let show = get_show(&st.store, sid).map_err(|e| e.to_string())?;
    if show.mode == ShowMode::Connected {
        connected_triage_request(&mut st.store, sid, iid, false, Some(reason))
            .map_err(|e| e.to_string())?;
    } else {
        hoster_core::queue::decline_queue_item(&st.store, iid, reason)
            .map_err(|e| e.to_string())?;
    }
    st.emit_projection();
    Ok(Value::Null)
}

fn get_show_settings(st: &BridgeState, args: &Value) -> Result<Value, String> {
    let sid = args["showId"].as_i64().ok_or("missing showId")?;
    let show = get_show(&st.store, sid).map_err(|e| e.to_string())?;
    let event_id = show.cloud_event_id.ok_or("show is not linked")?;
    let policies = st
        .client()?
        .get_event_policies(&event_id)
        .map_err(|e| e.to_string())?;
    serde_json::to_value(policies).map_err(|e| e.to_string())
}

fn update_show_settings(st: &mut BridgeState, args: &Value) -> Result<Value, String> {
    let p = &args["patch"];
    let sid = p["show_id"].as_i64().ok_or("missing show_id")?;
    let mut patch = p.as_object().ok_or("missing patch")?.clone();
    patch.remove("show_id");
    let client = st.client()?;
    if let Some(error) =
        update_connected_show_policies(&mut st.store, &client, sid, &Value::Object(patch))
            .map_err(|e| e.to_string())?
    {
        st.emit(
            "booth",
            "playback:error",
            json!(format!(
                "Show policies saved. Local refresh failed. {error}"
            )),
        );
    }
    st.emit_projection();
    Ok(Value::Null)
}

fn sync_now(st: &mut BridgeState) -> Result<Value, String> {
    if let Ok(rec) = recover_session(&st.store)
        && let Some(show) = rec.active_show
        && show.mode == ShowMode::Connected
    {
        let c = st.client()?;
        let mut saw_conflict = false;
        let mut saw_offline: Option<String> = None;
        for _ in 0..32 {
            match drain_outbox_once(&mut st.store, &c, show.id) {
                Ok(DrainOutcome::Empty) => break,
                Ok(DrainOutcome::Applied { .. }) => continue,
                Ok(DrainOutcome::ConflictRequiresChoice {
                    seq,
                    expected_version,
                    current_version,
                }) => {
                    saw_conflict = true;
                    st.emit(
                        "booth",
                        "booth:conflict",
                        json!({
                            "seq": seq,
                            "expected_queue_version": expected_version,
                            "current_queue_version": current_version,
                        }),
                    );
                    break;
                }
                Ok(_) => break,
                Err(e) => {
                    saw_offline = Some(e.to_string());
                    break;
                }
            }
        }
        if let Some(err) = saw_offline {
            st.emit(
                "booth",
                "booth:sync-health",
                json!({ "status": "offline", "message": format!("Offline — Queuing Sync ({err})") }),
            );
        } else if !saw_conflict {
            match poll_and_merge_cloud_queue(&mut st.store, &c, show.id, false) {
                Ok(_) => st.emit(
                    "booth",
                    "booth:sync-health",
                    json!({ "status": "ok", "message": "" }),
                ),
                Err(e) => st.emit(
                    "booth",
                    "booth:sync-health",
                    json!({ "status": "offline", "message": format!("Offline — Queuing Sync ({e})") }),
                ),
            }
        }
        st.emit_projection();
        st.emit("booth", "booth:snapshot-updated", Value::Null);
    }
    Ok(Value::Null)
}

fn restart_event(st: &mut BridgeState, args: &Value) -> Result<Value, String> {
    let sid = args["showId"].as_i64().ok_or("missing showId")?;
    let clear = args["clearSession"].as_bool().unwrap_or(false);
    let show = get_show(&st.store, sid).map_err(|e| e.to_string())?;
    let event_id = show.cloud_event_id.ok_or("show is not linked")?;
    let ev_val = st
        .client()?
        .restart_event(&event_id, clear)
        .map_err(|e| e.to_string())?;
    let ev: CloudEvent = serde_json::from_value(ev_val).map_err(|e| e.to_string())?;
    apply_connected_restart(&mut st.store, sid, &ev, &show.status, clear)
        .map_err(|e| e.to_string())?;
    st.emit_projection();
    Ok(Value::Null)
}

fn detach_show(st: &mut BridgeState, args: &Value) -> Result<Value, String> {
    let sid = args["showId"].as_i64().ok_or("missing showId")?;
    st.store
        .conn()
        .execute(
            "UPDATE shows SET status = 'detached' WHERE id = ?1 AND status != 'ended'",
            [sid],
        )
        .map_err(|e| e.to_string())?;
    st.transport.scene = StageScene::Idle;
    st.transport.is_playing = false;
    st.transport.vibe_playing = true;
    st.visual_mode = StageVisualMode::IdleBackdrop;
    st.emit_projection();
    Ok(Value::Null)
}

fn set_track_visibility(st: &mut BridgeState, args: &Value) -> Result<Value, String> {
    let tid = args["trackId"].as_i64().ok_or("missing trackId")?;
    let hidden = args["hidden"].as_bool().unwrap_or(false);
    st.store
        .set_track_hidden(tid, hidden)
        .map_err(|e| e.to_string())?;
    st.rebuild_search();
    st.emit("booth", "booth:snapshot-updated", Value::Null);
    Ok(Value::Null)
}

fn link_songbook(st: &mut BridgeState, args: &Value) -> Result<Value, String> {
    let link = json!({
        "songbook_id": args["songbookId"].as_str().unwrap_or("").trim(),
        "songbook_name": args["songbookName"].as_str().unwrap_or("").trim(),
        "last_synced_at": Value::Null,
        "last_synced_count": 0,
        "remote_prefix": "",
        "local_prefix": "",
    });
    let _ = st.store.set_setting("linked_songbook", &link.to_string());
    st.emit("booth", "booth:snapshot-updated", Value::Null);
    Ok(link)
}

fn unlink_songbook(st: &mut BridgeState) -> Result<Value, String> {
    let _ = st.store.delete_setting("linked_songbook");
    st.emit("booth", "booth:snapshot-updated", Value::Null);
    Ok(Value::Null)
}
