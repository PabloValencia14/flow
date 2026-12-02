PRAGMA journal_mode=WAL;
PRAGMA foreign_keys=ON;
CREATE TABLE IF NOT EXISTS devices (
device_id TEXT PRIMARY KEY,
name TEXT NOT NULL,
platform TEXT NOT NULL,
version TEXT,
last_seen TEXT NOT NULL,
last_server_seq INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS settings (
key TEXT PRIMARY KEY,
value_json TEXT NOT NULL,
updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS app_profiles (
profile_id TEXT PRIMARY KEY,
payload_json TEXT NOT NULL,
updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dictionary (
entry_id TEXT PRIMARY KEY,
payload_json TEXT NOT NULL,
updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dictionary_aliases (
alias_id TEXT PRIMARY KEY,
payload_json TEXT NOT NULL,
updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS snippets (
snippet_id TEXT PRIMARY KEY,
payload_json TEXT NOT NULL,
updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dictations (
dictation_id TEXT PRIMARY KEY,
payload_json TEXT NOT NULL,
updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS corrections (
correction_id TEXT PRIMARY KEY,
payload_json TEXT NOT NULL,
updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS transforms (
transform_id TEXT PRIMARY KEY,
payload_json TEXT NOT NULL,
updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS meetings (
meeting_id TEXT PRIMARY KEY,
title TEXT NOT NULL,
started_at TEXT NOT NULL,
summary TEXT,
knowledge_path TEXT
);
CREATE TABLE IF NOT EXISTS meeting_segments (
segment_id TEXT PRIMARY KEY,
meeting_id TEXT NOT NULL,
payload_json TEXT NOT NULL,
FOREIGN KEY(meeting_id) REFERENCES meetings(meeting_id)
);
CREATE TABLE IF NOT EXISTS audio_assets (
asset_id TEXT PRIMARY KEY,
meeting_id TEXT NOT NULL,
path TEXT NOT NULL,
sha256 TEXT,
FOREIGN KEY(meeting_id) REFERENCES meetings(meeting_id)
);
CREATE TABLE IF NOT EXISTS sync_events (
server_seq INTEGER PRIMARY KEY AUTOINCREMENT,
event_id TEXT NOT NULL UNIQUE,
device_id TEXT NOT NULL,
entity TEXT NOT NULL,
entity_id TEXT NOT NULL,
operation TEXT NOT NULL,
payload_json TEXT NOT NULL,
created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS ix_sync_events_entity ON sync_events(entity, entity_id);
CREATE TABLE IF NOT EXISTS device_state (
device_id TEXT PRIMARY KEY,
last_server_seq INTEGER NOT NULL DEFAULT 0
);
