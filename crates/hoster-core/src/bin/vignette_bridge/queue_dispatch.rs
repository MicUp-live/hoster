use std::path::Path;

use hoster_core::library::identity::canonical_key;
use hoster_core::library::scanner::scan_root;
use hoster_core::profile::{BoothAction, CustomizationProfile};
use hoster_core::queue::connected_ops::{
    connected_add_walkup_after_stage_lock, connected_call_up_next, connected_cancel_item,
    connected_complete_item, connected_defer_item, connected_edit_request,
    connected_reorder_active,
};
use hoster_core::queue::outbox::list_outbox;
use hoster_core::queue::types::{QueueItemPatch, ShowMode, WalkupInput};
use hoster_core::queue::{
    add_walkup, call_to_stage, complete_item, create_offline_show, defer_three, edit_queue_item,
    get_queue_item, get_show, list_active_queue, recover_session, remove_queue_item,
    reorder_active_queue, requeue_from_history, set_show_status, update_show_announcement,
};
use hoster_core::stage::{DisplayStatus, StageScene, StageVisualMode};
use hoster_core::store::Store;
use serde_json::{Value, json};

use crate::BridgeState;

pub fn dispatch_local(st: &mut BridgeState, cmd: &str, args: Value) -> Result<Value, String> {
    match cmd {
        "get_customization_profile" => {
            Ok(serde_json::to_value(CustomizationProfile::default_dark_sticker()).unwrap())
        }
        "get_stage_projection_cmd" => Ok(serde_json::to_value(st.build_projection()?).unwrap()),
        "get_booth_snapshot" => {
            let proj = st.build_projection()?;
            let rec = recover_session(&st.store).map_err(|e| e.to_string())?;
            let (staging, outbox_n, conflict) = match rec.active_show.as_ref() {
                Some(s) => (
                    st.list_staging(s.id),
                    list_outbox(&st.store, s.id).map(|v| v.len()).unwrap_or(0),
                    st.active_conflict(s.id),
                ),
                None => (Vec::new(), 0, None),
            };
            let all_tracks = st.store.list_tracks().unwrap_or_default();
            let mut qmeta = serde_json::Map::new();
            for item in &rec.active_queue {
                let matched = item
                    .track_id
                    .and_then(|tid| all_tracks.iter().find(|t| t.id == tid))
                    .or_else(|| {
                        (!item.song_id.is_empty())
                            .then(|| {
                                all_tracks
                                    .iter()
                                    .find(|t| t.song_id == item.song_id && t.is_available)
                            })
                            .flatten()
                    });
                let val = match matched {
                    Some(t) => json!({
                        "duration_ms": t.duration_ms.unwrap_or(218_000),
                        "has_local_file": true,
                        "is_available": t.is_available
                    }),
                    None => json!({
                        "duration_ms": null,
                        "has_local_file": false,
                        "is_available": false
                    }),
                };
                qmeta.insert(item.id.to_string(), val);
            }
            Ok(json!({
                "active_show": rec.active_show,
                "staging_queue": staging,
                "active_queue": rec.active_queue,
                "history": rec.history,
                "display_status": st.display_manager.status(),
                "stage_projection": proj,
                "pat_configured": st.pat.is_some(),
                "library_roots": st.store.list_library_roots().unwrap_or_default(),
                "brand_preferences": st.store.list_brand_preferences().unwrap_or_default(),
                "transport": st.transport,
                "preview": st.preview,
                "queue_track_meta": qmeta,
                "outbox_pending": outbox_n,
                "active_conflict": conflict,
                "linked_songbook": st
                    .store
                    .get_setting("linked_songbook")
                    .ok()
                    .flatten()
                    .and_then(|s| serde_json::from_str::<Value>(&s).ok()),
            }))
        }
        "list_stage_monitors" => Ok(serde_json::to_value(&st.monitors).unwrap()),
        "assign_stage_monitor" => {
            let id = args["monitorId"].as_str().unwrap_or("").to_string();
            let status: DisplayStatus = st.display_manager.assign_monitor(id, &st.monitors).clone();
            let val = serde_json::to_value(&status).unwrap();
            st.emit("booth", "stage:display-status", val.clone());
            Ok(val)
        }
        "clear_stage_monitor_cmd" => {
            let status: DisplayStatus = st
                .display_manager
                .assign_monitor(String::new(), &st.monitors)
                .clone();
            let val = serde_json::to_value(&status).unwrap();
            st.emit("booth", "stage:display-status", val.clone());
            Ok(val)
        }
        "toggle_stage_capture_window_cmd" => {
            st.emit_projection();
            Ok(Value::Null)
        }
        "list_audio_devices_cmd" => Ok(json!([
            { "name": "Built-in Stereo Output", "max_channels": 2, "is_default": true },
            { "name": "Laptop Headphones (Built-in)", "max_channels": 2, "is_default": false },
            { "name": "USB 4-Ch DJ Mixer", "max_channels": 4, "is_default": false }
        ])),
        "set_audio_output_cmd" => {
            st.transport.audio_device = args["deviceName"].as_str().map(str::to_string);
            let routing = args["routing"]
                .as_str()
                .unwrap_or("unified_stereo")
                .to_string();
            let _ = st
                .store
                .set_setting("audio_routing", &json!(routing).to_string());
            st.transport.audio_routing = routing;
            Ok(serde_json::to_value(&st.transport).unwrap())
        }
        "create_offline_show_cmd" => {
            let name = args["name"].as_str().unwrap_or("Offline Show");
            let venue = args["venueName"].as_str().unwrap_or("");
            let show = create_offline_show(&st.store, name, venue).map_err(|e| e.to_string())?;
            st.emit_projection();
            Ok(serde_json::to_value(show).unwrap())
        }
        "set_show_status_cmd" => {
            let sid = args["showId"].as_i64().ok_or("missing showId")?;
            let status = args["status"].as_str().ok_or("missing status")?;
            let show = set_show_status(&st.store, sid, status).map_err(|e| e.to_string())?;
            if status == "ended" {
                st.transport.scene = StageScene::Idle;
                st.transport.is_playing = false;
                st.transport.vibe_playing = true;
                st.visual_mode = StageVisualMode::IdleBackdrop;
            }
            st.emit_projection();
            Ok(serde_json::to_value(show).unwrap())
        }
        "update_announcement_cmd" => {
            let sid = args["showId"].as_i64().ok_or("missing showId")?;
            let ann = args["announcement"].as_str().unwrap_or("");
            let show = update_show_announcement(&st.store, sid, ann).map_err(|e| e.to_string())?;
            st.emit_projection();
            Ok(serde_json::to_value(show).unwrap())
        }
        "add_walkup_cmd" => {
            let req = &args["req"];
            let sid = req["show_id"].as_i64().ok_or("missing show_id")?;
            let input = WalkupInput {
                singer_name: req["singer_name"].as_str().unwrap_or("").to_string(),
                track_id: req["track_id"].as_i64(),
                song_id: req["song_id"].as_str().unwrap_or("").to_string(),
                song_title: req["song_title"].as_str().unwrap_or("").to_string(),
                song_artist: req["song_artist"].as_str().unwrap_or("").to_string(),
                key_change: req["key_change"].as_i64().unwrap_or(0) as i8,
                notes: req["notes"].as_str().unwrap_or("").to_string(),
            };
            let show = get_show(&st.store, sid).map_err(|e| e.to_string())?;
            let created = if show.mode == ShowMode::Connected {
                connected_add_walkup_after_stage_lock(&mut st.store, sid, input)
                    .map_err(|e| e.to_string())?
            } else {
                add_walkup(&mut st.store, sid, input).map_err(|e| e.to_string())?
            };
            let item = if req["tempo_ratio"].is_f64() || req["multiplex_mode"].is_string() {
                edit_queue_item(
                    &st.store,
                    created.id,
                    QueueItemPatch {
                        tempo_ratio: req["tempo_ratio"].as_f64().map(|v| v as f32),
                        multiplex_mode: req["multiplex_mode"].as_str().map(str::to_string),
                        ..Default::default()
                    },
                )
                .map_err(|e| e.to_string())?
            } else {
                created
            };
            st.emit_projection();
            Ok(serde_json::to_value(item).unwrap())
        }
        "call_to_stage_cmd" => {
            let sid = args["showId"].as_i64().ok_or("missing showId")?;
            let iid = args["itemId"].as_i64().ok_or("missing itemId")?;
            let show = get_show(&st.store, sid).map_err(|e| e.to_string())?;
            let item = if show.mode == ShowMode::Connected {
                connected_call_up_next(&mut st.store, sid, iid)
                    .map(|(it, _)| it)
                    .map_err(|e| e.to_string())?
            } else {
                call_to_stage(&mut st.store, sid, iid).map_err(|e| e.to_string())?
            };
            st.transport.scene = StageScene::CallToStage;
            st.transport.is_playing = false;
            st.emit_projection();
            Ok(serde_json::to_value(item).unwrap())
        }
        "defer_three_cmd" => {
            let sid = args["showId"].as_i64().ok_or("missing showId")?;
            let iid = args["itemId"].as_i64().ok_or("missing itemId")?;
            let show = get_show(&st.store, sid).map_err(|e| e.to_string())?;
            let q = if show.mode == ShowMode::Connected {
                connected_defer_item(&mut st.store, sid, iid).map_err(|e| e.to_string())?;
                list_active_queue(&st.store, sid).map_err(|e| e.to_string())?
            } else {
                defer_three(&mut st.store, sid, iid).map_err(|e| e.to_string())?
            };
            st.emit_projection();
            Ok(serde_json::to_value(q).unwrap())
        }
        "reorder_queue_cmd" => {
            let sid = args["showId"].as_i64().ok_or("missing showId")?;
            let ids: Vec<i64> =
                serde_json::from_value(args["orderedIds"].clone()).map_err(|e| e.to_string())?;
            let show = get_show(&st.store, sid).map_err(|e| e.to_string())?;
            let q = if show.mode == ShowMode::Connected {
                let active = list_active_queue(&st.store, sid).map_err(|e| e.to_string())?;
                let cids: Vec<String> = ids
                    .iter()
                    .filter_map(|id| {
                        active
                            .iter()
                            .find(|a| a.id == *id)?
                            .cloud_request_id
                            .clone()
                    })
                    .collect();
                if !cids.is_empty() {
                    connected_reorder_active(&mut st.store, sid, &cids)
                        .map_err(|e| e.to_string())?;
                    list_active_queue(&st.store, sid).map_err(|e| e.to_string())?
                } else {
                    reorder_active_queue(&mut st.store, sid, &ids).map_err(|e| e.to_string())?
                }
            } else {
                reorder_active_queue(&mut st.store, sid, &ids).map_err(|e| e.to_string())?
            };
            st.emit_projection();
            Ok(serde_json::to_value(q).unwrap())
        }
        "remove_queue_item_cmd" => {
            let iid = args["itemId"].as_i64().ok_or("missing itemId")?;
            let item = get_queue_item(&st.store, iid).map_err(|e| e.to_string())?;
            let show = get_show(&st.store, item.show_id).map_err(|e| e.to_string())?;
            if show.mode == ShowMode::Connected {
                connected_cancel_item(&mut st.store, show.id, iid).map_err(|e| e.to_string())?;
            } else {
                remove_queue_item(&st.store, iid).map_err(|e| e.to_string())?;
            }
            st.emit_projection();
            Ok(Value::Null)
        }
        "update_queue_item_key_cmd" => {
            let iid = args["itemId"].as_i64().ok_or("missing itemId")?;
            let kc = args["keyChange"].as_i64().unwrap_or(0) as i8;
            let it = edit_queue_item(
                &st.store,
                iid,
                QueueItemPatch {
                    key_change: Some(kc),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;
            st.emit_projection();
            Ok(serde_json::to_value(it).unwrap())
        }
        "edit_queue_item_cmd" => {
            let p = &args["patch"];
            let iid = p["item_id"].as_i64().ok_or("missing item_id")?;
            let patch = QueueItemPatch {
                singer_name: p["singer_name"].as_str().map(str::to_string),
                song_title: p["song_title"].as_str().map(str::to_string),
                song_artist: p["song_artist"].as_str().map(str::to_string),
                notes: p["notes"].as_str().map(str::to_string),
                ..Default::default()
            };
            let existing = get_queue_item(&st.store, iid).map_err(|e| e.to_string())?;
            let show = get_show(&st.store, existing.show_id).map_err(|e| e.to_string())?;
            let it = if show.mode == ShowMode::Connected {
                connected_edit_request(&mut st.store, show.id, iid, patch)
                    .map_err(|e| e.to_string())?
                    .0
            } else {
                edit_queue_item(&st.store, iid, patch).map_err(|e| e.to_string())?
            };
            st.emit_projection();
            Ok(serde_json::to_value(it).unwrap())
        }
        "list_track_versions_cmd" => {
            let title = args["songTitle"].as_str().unwrap_or("");
            let artist = args["songArtist"].as_str().unwrap_or("");
            let key = canonical_key(artist, title);
            let opts: Vec<Value> = st
                .store
                .list_tracks()
                .unwrap_or_default()
                .into_iter()
                .filter(|t| t.is_available && t.canonical_key == key)
                .map(
                    |t| json!({ "id": t.id, "brand": t.brand, "disc": t.disc, "format": t.format }),
                )
                .collect();
            Ok(Value::Array(opts))
        }
        "swap_queue_item_version_cmd" => {
            let iid = args["itemId"].as_i64().ok_or("missing itemId")?;
            let tid = args["trackId"].as_i64().ok_or("missing trackId")?;
            let track = st
                .store
                .list_tracks()
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|t| t.id == tid)
                .ok_or("track not found")?;
            let it = edit_queue_item(
                &st.store,
                iid,
                QueueItemPatch {
                    track_id: Some(Some(track.id)),
                    song_id: Some(track.song_id),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;
            st.emit_projection();
            Ok(serde_json::to_value(it).unwrap())
        }
        "requeue_from_history_cmd" => {
            let sid = args["showId"].as_i64().ok_or("missing showId")?;
            let hid = args["historyItemId"]
                .as_i64()
                .ok_or("missing historyItemId")?;
            let it = requeue_from_history(&mut st.store, sid, hid).map_err(|e| e.to_string())?;
            st.emit_projection();
            Ok(serde_json::to_value(it).unwrap())
        }
        "search_library_cmd" => {
            let q = args["query"].as_str().unwrap_or("");
            let limit = args["limit"].as_u64().unwrap_or(50) as usize;
            Ok(serde_json::to_value(st.search_index.search(q, limit)).unwrap())
        }
        "scan_library_root_cmd" => {
            let p = args["rootPath"].as_str().ok_or("missing rootPath")?;
            let rep = scan_root(&mut st.store, Path::new(p)).map_err(|e| e.to_string())?;
            st.rebuild_search();
            Ok(json!(rep.indexed))
        }
        "remove_library_root_cmd" => {
            let rid = args["rootId"].as_i64().ok_or("missing rootId")?;
            st.store
                .remove_library_root(rid)
                .map_err(|e| e.to_string())?;
            st.rebuild_search();
            Ok(Value::Null)
        }
        "set_brand_preferences_cmd" => {
            let brands: Vec<String> =
                serde_json::from_value(args["brands"].clone()).map_err(|e| e.to_string())?;
            st.store
                .set_brand_preferences(&brands)
                .map_err(|e| e.to_string())?;
            st.rebuild_search();
            Ok(Value::Null)
        }
        "set_tempo_cmd" => {
            let t = (args["tempoRatio"].as_f64().unwrap_or(1.0) as f32).clamp(0.80, 1.20);
            st.transport.tempo_ratio = t;
            if let Ok(rec) = recover_session(&st.store)
                && let Some(show) = rec.active_show
                && let Ok(q) = list_active_queue(&st.store, show.id)
                && let Some(first) = q.first()
            {
                let _ = edit_queue_item(
                    &st.store,
                    first.id,
                    QueueItemPatch {
                        tempo_ratio: Some(t),
                        ..Default::default()
                    },
                );
            }
            st.emit_projection();
            Ok(serde_json::to_value(&st.transport).unwrap())
        }
        "seek_stage_cmd" => {
            st.transport.audio_pts_ms = args["targetMs"]
                .as_u64()
                .unwrap_or(0)
                .min(st.transport.duration_ms);
            st.emit_projection();
            Ok(Value::Null)
        }
        "load_vibe_folder_cmd" => {
            let p = args["folderPath"].as_str().unwrap_or("");
            let _ = st.store.save_vibe_source(p, st.transport.vibe_shuffle, 0);
            st.transport.vibe_now_playing = Some("Vibe Filler Track 01".to_string());
            Ok(Value::Null)
        }
        "set_vibe_trim_cmd" => {
            let db = (args["db"].as_f64().unwrap_or(-6.0) as f32).clamp(-30.0, 0.0);
            st.transport.vibe_intermission_db = db;
            let _ = st
                .store
                .set_setting("vibe_intermission_db", &db.to_string());
            Ok(serde_json::to_value(&st.transport).unwrap())
        }
        "set_vibe_shuffle_cmd" => {
            st.transport.vibe_shuffle = args["shuffle"].as_bool().unwrap_or(true);
            Ok(serde_json::to_value(&st.transport).unwrap())
        }
        "dispatch_booth_action_cmd" => dispatch_booth_action(st, args),
        "__simulate_hdmi_disconnect" => {
            st.monitors.retain(|m| m.id != "HDMI-1:1920x1080");
            let status = st.display_manager.reconcile_monitors(&st.monitors).clone();
            st.emit(
                "booth",
                "stage:display-status",
                serde_json::to_value(&status).unwrap(),
            );
            st.emit_projection();
            Ok(serde_json::to_value(status).unwrap())
        }
        "__simulate_hdmi_reconnect" => {
            if !st.monitors.iter().any(|m| m.id == "HDMI-1:1920x1080") {
                st.monitors.push(hoster_core::stage::MonitorDescriptor {
                    id: "HDMI-1:1920x1080".to_string(),
                    name: "Venue Stage TV (HDMI)".to_string(),
                    width: 1920,
                    height: 1080,
                    x: 1440,
                    y: 0,
                    is_primary: false,
                });
            }
            let status = st.display_manager.reconcile_monitors(&st.monitors).clone();
            st.emit(
                "booth",
                "stage:display-status",
                serde_json::to_value(&status).unwrap(),
            );
            st.emit_projection();
            Ok(serde_json::to_value(status).unwrap())
        }
        "__reopen_db" => {
            st.store = Store::open(&st.db_path).map_err(|e| e.to_string())?;
            st.restore_settings();
            st.rebuild_search();
            st.emit_projection();
            Ok(Value::Null)
        }
        other => {
            if let Some(res) = crate::preview_dispatch::dispatch_preview_and_stage(st, other, args)
            {
                return res;
            }
            Ok(Value::Null)
        }
    }
}

fn dispatch_booth_action(st: &mut BridgeState, args: Value) -> Result<Value, String> {
    let action: BoothAction =
        serde_json::from_value(args["action"].clone()).map_err(|e| e.to_string())?;
    let rec = recover_session(&st.store).map_err(|e| e.to_string())?;
    let head = rec.active_show.as_ref().and_then(|s| {
        list_active_queue(&st.store, s.id)
            .ok()?
            .into_iter()
            .next()
            .map(|it| (s.clone(), it))
    });
    match action {
        BoothAction::CallOrStartSinger => {
            if let Some((show, first)) = head {
                match st.transport.scene {
                    StageScene::Idle => {
                        if show.mode == ShowMode::Connected {
                            let _ = connected_call_up_next(&mut st.store, show.id, first.id);
                        } else {
                            let _ = call_to_stage(&mut st.store, show.id, first.id);
                        }
                        st.transport.scene = StageScene::CallToStage;
                        st.transport.is_playing = false;
                    }
                    StageScene::CallToStage => {
                        st.transport.scene = StageScene::Performance;
                        st.transport.is_playing = true;
                        st.transport.vibe_playing = false;
                        st.start_stage_visual(&first);
                    }
                    StageScene::Performance => {
                        st.transport.is_playing = !st.transport.is_playing;
                    }
                }
            }
        }
        BoothAction::CompleteAndNext => {
            if let Some((show, first)) = head {
                let (disc, brand) = st.resolve_disc_brand(&first);
                if show.mode == ShowMode::Connected {
                    let _ =
                        connected_complete_item(&mut st.store, show.id, first.id, &disc, &brand);
                } else {
                    let _ = complete_item(&st.store, show.id, first.id, &disc, &brand);
                }
            }
            st.transport.scene = StageScene::Idle;
            st.transport.is_playing = false;
            st.transport.vibe_playing = true;
            st.visual_mode = StageVisualMode::IdleBackdrop;
        }
        BoothAction::CycleMultiplex => {
            st.transport.multiplex_mode = match st.transport.multiplex_mode.as_str() {
                "stereo" => "left_mono".to_string(),
                "left_mono" => "right_mono".to_string(),
                _ => "stereo".to_string(),
            };
            if let Some((_, first)) = head {
                let _ = edit_queue_item(
                    &st.store,
                    first.id,
                    QueueItemPatch {
                        multiplex_mode: Some(st.transport.multiplex_mode.clone()),
                        ..Default::default()
                    },
                );
            }
        }
        BoothAction::KeyStepDown | BoothAction::KeyStepUp | BoothAction::KeyReset => {
            if let Some((_, first)) = head {
                let nk = match action {
                    BoothAction::KeyStepDown => (first.key_change - 1).clamp(-6, 6),
                    BoothAction::KeyStepUp => (first.key_change + 1).clamp(-6, 6),
                    _ => 0,
                };
                let _ = edit_queue_item(
                    &st.store,
                    first.id,
                    QueueItemPatch {
                        key_change: Some(nk),
                        ..Default::default()
                    },
                );
            }
        }
        BoothAction::TogglePlayPause => {
            st.transport.is_playing = !st.transport.is_playing;
        }
        BoothAction::ToggleTalkover => {
            st.transport.talkover_active = !st.transport.talkover_active;
        }
        BoothAction::VibeTogglePlayPause => {
            st.transport.vibe_playing = !st.transport.vibe_playing;
        }
        BoothAction::VibeSkipTrack => {
            st.transport.vibe_now_playing = Some("Vibe Filler Track 02".to_string());
        }
        _ => {}
    }
    st.emit_projection();
    Ok(serde_json::to_value(&st.transport).unwrap())
}
