use flow_core::protocol::*;
use serde_json::{json, from_value, to_value};
#[test]
fn push_preserves_v1_wire_names_and_payload() {
    let wire = json!({"deviceId":"msi-pablo","operations":[{"eventId":"019","entity":"dictations","entityId":"123","operation":"create","payload":{"text":"hola","language":"es"}}]});
    let request: SyncPushRequest = from_value(wire.clone()).unwrap();
    assert_eq!(request.operations[0].event_id.as_deref(), Some("019"));
    assert_eq!(to_value(request).unwrap(), wire);
}
#[test]
fn meeting_defaults_match_hub() {
    let meeting: MeetingRequest = from_value(json!({"title":"Reunión"})).unwrap();
    assert!(meeting.export_to_knowledge);
    assert_eq!(meeting.duration_ms, 0);
    assert!(meeting.segments.is_none());
    let json = to_value(meeting).unwrap();
    assert_eq!(json["exportToKnowledge"], true);
    assert_eq!(json["durationMs"], 0);
}
#[test]
fn event_camel_case_and_sequence() {
    let wire = json!({"serverSeq":42,"eventId":"ev","deviceId":"dev","entity":"settings","entityId":"style_work","operation":"upsert","payload":{"value":"technical"},"createdAt":"2026-10-30T12:00:00+00:00"});
    let event: SyncEvent = from_value(wire.clone()).unwrap();
    assert_eq!(event.server_seq, 42);
    assert_eq!(to_value(event).unwrap(), wire);
}
