//! FlowHub v1 wire models. Timestamps remain strings to preserve the existing wire representation.
use serde::{Deserialize, Serialize};

fn default_true() -> bool { true }

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRequest {
    pub device_id: String,
    pub name: String,
    pub platform: String,
    #[serde(default)]
    pub version: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SyncPushRequest {
    pub device_id: String,
    pub operations: Vec<SyncOperationRequest>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SyncOperationRequest {
    #[serde(default)]
    pub event_id: Option<String>,
    pub entity: String,
    pub entity_id: String,
    pub operation: String,
    pub payload: serde_json::Value,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MeetingRequest {
    pub title: String,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub participants: Option<Vec<String>>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub agreements: Option<Vec<String>>,
    #[serde(default)]
    pub tasks: Option<Vec<String>>,
    #[serde(default)]
    pub transcript: Option<String>,
    #[serde(default = "default_true")]
    pub export_to_knowledge: bool,
    #[serde(default)]
    pub meeting_id: Option<String>,
    #[serde(default)]
    pub ended_at: Option<String>,
    #[serde(default)]
    pub duration_ms: i64,
    #[serde(default)]
    pub segments: Option<Vec<MeetingSegmentRequest>>,
    #[serde(default)]
    pub audio_asset_id: Option<String>,
    #[serde(default)]
    pub audio_file_name: Option<String>,
    #[serde(default)]
    pub audio_sha256: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MeetingSegmentRequest {
    pub segment_id: String,
    pub speaker: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceView {
    pub device_id: String,
    pub name: String,
    pub platform: String,
    #[serde(default)]
    pub version: Option<String>,
    pub last_seen: String,
    pub last_server_seq: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SyncEvent {
    pub server_seq: i64,
    pub event_id: String,
    pub device_id: String,
    pub entity: String,
    pub entity_id: String,
    pub operation: String,
    pub payload: serde_json::Value,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MeetingView {
    pub meeting_id: String,
    pub title: String,
    pub started_at: String,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub knowledge_path: Option<String>,
    #[serde(default)]
    pub text_path: Option<String>,
    #[serde(default)]
    pub ended_at: Option<String>,
    #[serde(default)]
    pub duration_ms: i64,
    #[serde(default)]
    pub audio_asset_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MeetingSyncPayload {
    #[serde(default)]
    pub meeting_id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub ended_at: Option<String>,
    #[serde(default)]
    pub duration_ms: i64,
    #[serde(default)]
    pub participants: Option<Vec<String>>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub agreements: Option<Vec<String>>,
    #[serde(default)]
    pub tasks: Option<Vec<String>>,
    #[serde(default)]
    pub transcript: Option<String>,
    #[serde(default)]
    pub segments: Option<Vec<MeetingSegmentRequest>>,
    #[serde(default)]
    pub audio_asset_id: Option<String>,
    #[serde(default)]
    pub audio_file_name: Option<String>,
    #[serde(default)]
    pub audio_sha256: Option<String>,
    #[serde(default = "default_true")]
    pub export_to_knowledge: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AudioAssetView {
    pub asset_id: String,
    pub path: String,
    pub content_type: String,
    pub sha256: String,
    pub length: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SyncPushResponse {
    pub accepted: usize,
    pub acknowledged_event_ids: Vec<String>,
    pub server_seq: Option<i64>,
    pub events: Vec<SyncEvent>,
}
