use hoster_core::queue::types::{QueueItemPatch, ShowMode};
use hoster_core::queue::{
    edit_queue_item, get_queue_item, list_active_queue, normalize_multiplex_mode, recover_session,
    stop_stage_item,
};
use hoster_core::stage::{StageScene, StageVisualMode};
use serde_json::{Value, json};

use crate::{BridgeState, PreviewState};

pub fn dispatch_preview_and_stage(
    st: &mut BridgeState,
    cmd: &str,
    args: Value,
) -> Option<Result<Value, String>> {
    match cmd {
        "set_stage_gain_cmd" => {
            st.transport.stage_gain_db =
                (args["db"].as_f64().unwrap_or(0.0) as f32).clamp(-30.0, 6.0);
            Some(Ok(serde_json::to_value(&st.transport).unwrap()))
        }
        "set_talkover_cmd" => {
            st.transport.talkover_active = args["active"].as_bool().unwrap_or(false);
            Some(Ok(serde_json::to_value(&st.transport).unwrap()))
        }
        "restart_stage_cmd" => {
            st.transport.audio_pts_ms = 0;
            st.emit_projection();
            Some(Ok(Value::Null))
        }
        "stop_stage_cmd" => {
            if let Ok(rec) = recover_session(&st.store)
                && let Some(show) = rec.active_show
                && show.mode == ShowMode::Offline
                && let Ok(q) = list_active_queue(&st.store, show.id)
                && let Some(head) = q.first()
                && head.status == "up_next"
            {
                let _ = stop_stage_item(&st.store, show.id, head.id);
            }
            st.transport.scene = StageScene::Idle;
            st.transport.is_playing = false;
            st.transport.vibe_playing = true;
            st.visual_mode = StageVisualMode::IdleBackdrop;
            st.emit_projection();
            Some(Ok(serde_json::to_value(&st.transport).unwrap()))
        }
        "preview_load_track_cmd" => Some(handle_preview_load_track(st, args)),
        "preview_load_queue_item_cmd" => Some(handle_preview_load_item(st, args)),
        "preview_set_paused_cmd" => {
            st.preview.is_playing = !args["paused"].as_bool().unwrap_or(false);
            let pv = serde_json::to_value(&st.preview).unwrap();
            st.emit("booth", "preview:tick", pv);
            Some(Ok(Value::Null))
        }
        "preview_set_dsp_cmd" => {
            if let Some(kc) = args["keyChange"].as_i64() {
                st.preview.key_change = (kc as i8).clamp(-6, 6);
            }
            if let Some(t) = args["tempoRatio"].as_f64() {
                st.preview.tempo_ratio = (t as f32).clamp(0.80, 1.20);
            }
            if let Some(m) = args["multiplexMode"].as_str() {
                st.preview.multiplex_mode = normalize_multiplex_mode(m).to_string();
            }
            let pv = serde_json::to_value(&st.preview).unwrap();
            st.emit("booth", "preview:tick", pv.clone());
            Some(Ok(pv))
        }
        "preview_seek_cmd" => {
            st.preview.position_ms = args["targetMs"]
                .as_u64()
                .unwrap_or(0)
                .min(st.preview.duration_ms);
            let pv = serde_json::to_value(&st.preview).unwrap();
            st.emit("booth", "preview:tick", pv);
            Some(Ok(Value::Null))
        }
        "preview_stop_cmd" => {
            let dev = st.preview.audio_device.clone();
            st.preview = PreviewState {
                audio_device: dev,
                ..Default::default()
            };
            let pv = serde_json::to_value(&st.preview).unwrap();
            st.emit("booth", "preview:tick", pv);
            Some(Ok(Value::Null))
        }
        "preview_apply_to_queue_item_cmd" => Some(handle_preview_apply(st, args)),
        "set_preview_audio_output_cmd" => {
            let dev = args["deviceName"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            st.preview.audio_device = dev.clone();
            if let Some(d) = dev {
                let _ = st
                    .store
                    .set_setting("preview_audio_device", &json!(d).to_string());
            } else {
                let _ = st.store.delete_setting("preview_audio_device");
            }
            let pv = serde_json::to_value(&st.preview).unwrap();
            st.emit("booth", "preview:tick", pv.clone());
            Some(Ok(pv))
        }
        _ => None,
    }
}

fn handle_preview_load_track(st: &mut BridgeState, args: Value) -> Result<Value, String> {
    let tid = args["trackId"].as_i64().ok_or("missing trackId")?;
    let track = st
        .store
        .list_tracks()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|t| t.id == tid)
        .ok_or("track not found")?;
    st.preview.active = true;
    st.preview.is_playing = true;
    st.preview.track_id = Some(track.id);
    st.preview.queue_item_id = None;
    st.preview.title = track.title;
    st.preview.artist = track.artist;
    st.preview.position_ms = 24_000;
    st.preview.duration_ms = track.duration_ms.unwrap_or(218_000) as u64;
    st.preview.key_change = args["keyChange"].as_i64().unwrap_or(0) as i8;
    st.preview.tempo_ratio = args["tempoRatio"].as_f64().unwrap_or(1.0) as f32;
    st.preview.multiplex_mode = "stereo".to_string();
    st.preview.visual_kind = "lrc".to_string();
    st.preview.active_lyric = format!("♪ {} — {} ♪", st.preview.title, st.preview.artist);
    let pv = serde_json::to_value(&st.preview).unwrap();
    st.emit("booth", "preview:tick", pv);
    Ok(Value::Null)
}

fn handle_preview_load_item(st: &mut BridgeState, args: Value) -> Result<Value, String> {
    let iid = args["itemId"].as_i64().ok_or("missing itemId")?;
    let item = get_queue_item(&st.store, iid).map_err(|e| e.to_string())?;
    st.preview.active = true;
    st.preview.is_playing = true;
    st.preview.track_id = item.track_id;
    st.preview.queue_item_id = Some(item.id);
    st.preview.title = item.song_title;
    st.preview.artist = item.song_artist;
    st.preview.position_ms = 18_000;
    st.preview.duration_ms = 218_000;
    st.preview.key_change = item.key_change;
    st.preview.tempo_ratio = item.tempo_ratio;
    st.preview.multiplex_mode = item.multiplex_mode;
    st.preview.visual_kind = "lrc".to_string();
    st.preview.active_lyric = format!("♪ {} — {} ♪", st.preview.title, st.preview.artist);
    let pv = serde_json::to_value(&st.preview).unwrap();
    st.emit("booth", "preview:tick", pv);
    Ok(Value::Null)
}

fn handle_preview_apply(st: &mut BridgeState, args: Value) -> Result<Value, String> {
    let iid = args["itemId"].as_i64().ok_or("missing itemId")?;
    let it = edit_queue_item(
        &st.store,
        iid,
        QueueItemPatch {
            key_change: Some(st.preview.key_change),
            tempo_ratio: Some(st.preview.tempo_ratio),
            multiplex_mode: Some(st.preview.multiplex_mode.clone()),
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())?;
    st.emit_projection();
    Ok(serde_json::to_value(it).unwrap())
}
