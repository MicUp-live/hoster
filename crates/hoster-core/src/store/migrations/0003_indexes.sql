-- Secondary indexes for library roots, cloud request lookups, and outbox drains

CREATE INDEX IF NOT EXISTS idx_tracks_root_id ON tracks(root_id);
CREATE INDEX IF NOT EXISTS idx_queue_items_show_cloud_req ON queue_items(show_id, cloud_request_id);
CREATE INDEX IF NOT EXISTS idx_sync_outbox_show_seq ON sync_outbox(show_id, seq);
