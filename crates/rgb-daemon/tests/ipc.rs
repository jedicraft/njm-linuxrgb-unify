use rgb_core::ipc::{DaemonRequest, DaemonResponse};

#[test]
fn daemon_request_json_round_trip() {
    let apply = DaemonRequest::Apply {
        profile: "default".into(),
    };
    let encoded = serde_json::to_string(&apply).unwrap();
    assert!(encoded.contains("apply"));
    let decoded: DaemonRequest = serde_json::from_str(&encoded).unwrap();
    match decoded {
        DaemonRequest::Apply { profile } => assert_eq!(profile, "default"),
        other => panic!("unexpected {other:?}"),
    }

    let status: DaemonRequest = serde_json::from_str(r#"{"method":"status"}"#).unwrap();
    assert!(matches!(status, DaemonRequest::Status));

    let snapshot: DaemonRequest = serde_json::from_str(r#"{"method":"snapshot"}"#).unwrap();
    assert!(matches!(snapshot, DaemonRequest::Snapshot));
}

#[test]
fn daemon_response_ok_and_error() {
    let ok = DaemonResponse::ok(serde_json::json!({"ready": true}));
    let encoded = serde_json::to_string(&ok).unwrap();
    assert!(encoded.contains("\"status\":\"ok\""));
    let err = DaemonResponse::error("nope");
    let encoded = serde_json::to_string(&err).unwrap();
    assert!(encoded.contains("nope"));
}
