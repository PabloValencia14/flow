PRAGMA journal_mode=WAL;
PRAGMA synchronous=FULL;
PRAGMA busy_timeout=5000;
CREATE TABLE IF NOT EXISTS sync_outbox (
event_id TEXT PRIMARY KEY,
entity TEXT NOT NULL,
entity_id TEXT NOT NULL,
operation TEXT NOT NULL,
payload_json TEXT NOT NULL,
created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS sync_state (
key TEXT PRIMARY KEY,
value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dictations_history (
id TEXT PRIMARY KEY,
text TEXT NOT NULL,
raw_transcript TEXT,
duration_seconds REAL DEFAULT 0,
word_count INTEGER DEFAULT 0,
created_at TEXT NOT NULL,
app_name TEXT,
is_favorite INTEGER DEFAULT 0
);
CREATE TABLE IF NOT EXISTS dictionary_entries (
id TEXT PRIMARY KEY,
word TEXT NOT NULL,
replacement TEXT,
category TEXT,
created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS snippets (
id TEXT PRIMARY KEY,
trigger TEXT NOT NULL,
expansion TEXT NOT NULL,
category TEXT,
created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS app_settings (
key TEXT PRIMARY KEY,
value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS meetings (
id TEXT PRIMARY KEY,
title TEXT NOT NULL,
started_at TEXT NOT NULL,
ended_at TEXT,
duration_ms INTEGER NOT NULL DEFAULT 0,
summary TEXT,
transcript TEXT,
participants_json TEXT NOT NULL DEFAULT '[]',
agreements_json TEXT NOT NULL DEFAULT '[]',
tasks_json TEXT NOT NULL DEFAULT '[]',
segments_json TEXT NOT NULL DEFAULT '[]',
audio_path TEXT,
audio_asset_id TEXT,
audio_file_name TEXT,
audio_sha256 TEXT,
is_synced INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS ix_meetings_started_at ON meetings(started_at DESC);
CREATE INDEX IF NOT EXISTS ix_dictations_created_at ON dictations_history(created_at DESC);
