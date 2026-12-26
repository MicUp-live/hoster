-- W15: Per-song tempo and multiplex settings on queue_items (zero bleed across singers).
ALTER TABLE queue_items ADD COLUMN tempo_ratio REAL NOT NULL DEFAULT 1.0;
ALTER TABLE queue_items ADD COLUMN multiplex_mode TEXT NOT NULL DEFAULT 'stereo';
