ALTER TABLE queue_items ADD COLUMN is_host_walkup INTEGER NOT NULL DEFAULT 0;

UPDATE queue_items
SET is_host_walkup = 1,
    cloud_request_id = lower(hex(randomblob(4)) || '-' || hex(randomblob(2)) || '-4'
        || substr(hex(randomblob(2)), 2) || '-8' || substr(hex(randomblob(2)), 2)
        || '-' || hex(randomblob(6)))
WHERE cloud_request_id IS NULL AND status IN ('accepted', 'up_next')
  AND show_id IN (SELECT id FROM shows WHERE mode = 'connected' AND status IN ('active', 'paused'));

INSERT INTO sync_outbox (show_id, idempotency_key, op_kind, target_cloud_id,
                         expected_queue_version, payload_json, created_at)
SELECT q.show_id, lower(hex(randomblob(4)) || '-' || hex(randomblob(2)) || '-4'
           || substr(hex(randomblob(2)), 2) || '-8' || substr(hex(randomblob(2)), 2)
           || '-' || hex(randomblob(6))), 'create_walkup', q.cloud_request_id,
       s.queue_version, json_object('request_id', q.cloud_request_id, 'song_id', q.song_id,
           'song_title', q.song_title, 'song_artist', q.song_artist,
           'singer_name', q.singer_name, 'key_change', q.key_change),
       q.created_at
FROM queue_items q JOIN shows s ON s.id = q.show_id
WHERE q.is_host_walkup = 1 ORDER BY q.local_rank, q.id;

INSERT INTO sync_outbox (show_id, idempotency_key, op_kind, target_cloud_id,
                         expected_queue_version, payload_json, created_at)
SELECT q.show_id, lower(hex(randomblob(4)) || '-' || hex(randomblob(2)) || '-4'
           || substr(hex(randomblob(2)), 2) || '-8' || substr(hex(randomblob(2)), 2)
           || '-' || hex(randomblob(6))), 'patch_status', q.cloud_request_id,
       s.queue_version, '{"status":"up_next"}', q.updated_at
FROM queue_items q JOIN shows s ON s.id = q.show_id
WHERE q.is_host_walkup = 1 AND q.status = 'up_next';
