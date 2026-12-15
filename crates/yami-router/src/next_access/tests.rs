use serde_json::json;

use super::*;
use crate::state_codec::decode_json;

fn module_access(json: &str) -> Access {
    #[derive(Deserialize)]
    struct Module {
        #[serde(default)]
        access: Access,
    }
    serde_json::from_str::<Module>(json).unwrap().access
}

fn worker() -> Access {
    serde_json::from_str(
        r#"{
        "publish":[{"example":{"ready":true}}],
        "subscribe":[{"example":{"request":true}}],
        "provide":["example.echo","example.echo"],
        "call":["chat.tools.catalog"]
    }"#,
    )
    .unwrap()
}

#[test]
fn managed_defaults_deny_every_direction_and_owner_is_explicit() {
    let document = json!({"example":{"request":null}});
    let channel = classify_publication(&document);
    let address = json!({"example":{"request":true}});
    for access in [
        Access::default(),
        module_access("{}"),
        module_access(r#"{"access":{}}"#),
        module_access(r#"{"access":{"publish":[],"subscribe":[],"call":[],"provide":[]}}"#),
    ] {
        assert!(!access.allows_publish(channel));
        assert!(!access.allows_delivery(channel));
        assert!(!access.allows_subscribe(&address));
        assert_eq!(
            access.check_call("example.echo"),
            Err(AdmissionError::PermissionDenied)
        );
        assert_eq!(
            access.check_provide(&["example.echo".into()]),
            Err(AdmissionError::PermissionDenied)
        );
        assert!(access.check_provide(&[]).unwrap().is_empty());
    }

    let owner = Access::owner();
    assert!(owner.allows_publish(None));
    assert!(owner.allows_delivery(None));
    assert!(owner.allows_subscribe(&json!(true)));
    assert!(owner.allows_subscribe(&json!({"example":{"*":true}})));
    assert!(owner.check_call("example.echo").is_ok());
    assert!(owner.check_provide(&["example.echo".into()]).is_ok());
    assert_eq!(
        owner.check_call("example.*"),
        Err(AdmissionError::InvalidCommand)
    );
}

#[test]
fn classify_once_and_check_both_sides_without_inspecting_payload() {
    let worker = worker();
    let owner = Access::owner();
    let original = br#" {"example":{"request":{"sender":"owner","extra":[1,null]}}} "#;
    let document = decode_json(original).unwrap();
    let channel = classify_publication(&document);
    assert!(owner.allows_publish(channel));
    assert!(worker.allows_delivery(channel));
    assert!(!worker.allows_publish(channel));
    assert_eq!(document["example"]["request"]["extra"], json!([1, null]));

    for payload in [
        json!(null),
        json!(false),
        json!(""),
        json!([]),
        json!({"private":{}}),
    ] {
        let document = json!({"example":{"ready":payload}});
        let channel = classify_publication(&document);
        assert!(worker.allows_publish(channel));
        assert!(!worker.allows_delivery(channel));
    }
    for document in [
        json!(null),
        json!([]),
        json!({}),
        json!({"example":null}),
        json!({"example":{"request": {},"ready":{}}}),
        json!({"example":{"request":{}},"private":{}}),
        json!({"example":{"":null}}),
        json!({"example":{"~*":null}}),
        json!({"example":{"#0":null}}),
        json!({"a.b":{"request":null}}),
        json!({"example":{"réquest":null}}),
    ] {
        let channel = classify_publication(&document);
        assert_eq!(channel, None, "{document}");
        assert!(!worker.allows_publish(channel));
        assert!(!worker.allows_delivery(channel));
        assert!(owner.allows_publish(channel));
        assert!(owner.allows_delivery(channel));
    }
    assert!(decode_json(br#"{"example":{"request":0,"reque\u0073t":1}}"#).is_err());
}

#[test]
fn subscription_admission_uses_exact_addresses_for_add_and_replace() {
    let access = worker();
    assert!(access.allows_subscribe(&json!({"example":{"request":true}})));
    for denied in [
        json!(true),
        json!(false),
        json!({"example":true}),
        json!({"example":{"*":true}}),
        json!({"example":{"ready":true}}),
        json!({"example":{"Request":true}}),
        json!({"example":{"request":false}}),
        json!({"example":{"request":{"detail":true}}}),
    ] {
        assert!(!access.allows_subscribe(&denied), "{denied}");
    }
}

#[test]
fn call_and_atomic_provide_distinguish_bad_format_from_denied() {
    let access = worker();
    assert!(access.check_call("chat.tools.catalog").is_ok());
    for denied in ["example.echo", "chat.tools.Catalog"] {
        assert_eq!(
            access.check_call(denied),
            Err(AdmissionError::PermissionDenied)
        );
    }
    for invalid in ["", "example.*", "example..echo", "écho"] {
        assert_eq!(
            access.check_call(invalid),
            Err(AdmissionError::InvalidCommand)
        );
    }
    let names = vec!["example.echo".into(); 40];
    assert_eq!(
        access.check_provide(&names),
        Ok(BTreeSet::from(["example.echo"]))
    );
    assert_eq!(
        access.check_provide(&["example.echo".into(), "chat.tools.catalog".into()]),
        Err(AdmissionError::PermissionDenied)
    );
    assert_eq!(
        access.check_provide(&["denied".into(), "bad.*".into()]),
        Err(AdmissionError::InvalidCommand)
    );
    let names: Vec<_> = (0..33).map(|index| format!("example.{index}")).collect();
    assert_eq!(
        Access::owner().check_provide(&names[..32]).unwrap().len(),
        32
    );
    assert_eq!(
        Access::owner().check_provide(&names),
        Err(AdmissionError::InvalidCommand)
    );
}

#[test]
fn reject_invalid_access_shapes_and_rules() {
    for raw in [
        "null",
        "[]",
        "true",
        r#"{"owner":true}"#,
        r#"{"read_variables":[]}"#,
        r#"{"publish":null}"#,
        r#"{"call":{}}"#,
        r#"{"provide":[null]}"#,
        r#"{"call":["example.*"]}"#,
        r#"{"call":["x..y"]}"#,
        r#"{"call":[],"call":[]}"#,
        r#"{"publish":[true]}"#,
        r#"{"publish":[["example",{"request":true}]]}"#,
        r#"{"publish":[{}]}"#,
        r#"{"publish":[{"example":true}]}"#,
        r#"{"publish":[{"example":{"request":false}}]}"#,
        r#"{"publish":[{"example":{"request":true,"request":true}}]}"#,
        r#"{"publish":[{"example":{"request":true},"ex\u0061mple":{"request":true}}]}"#,
        r#"{"subscribe":[{"example":{"a":true,"b":true}}]}"#,
        r#"{"subscribe":[{"example":{"*":true}}]}"#,
        r#"{"subscribe":[{"example":{"~*":true}}]}"#,
        r##"{"subscribe":[{"example":{"#0":true}}]}"##,
        r#"{"subscribe":[{"example":{"":true}}]}"#,
        r#"{"subscribe":[{"example":{"request":{"deep":true}}}]}"#,
    ] {
        assert!(serde_json::from_str::<Access>(raw).is_err(), "{raw}");
    }
    for (field, rule) in [
        ("call", json!("example.echo")),
        ("provide", json!("example.echo")),
        ("publish", json!({"example":{"request":true}})),
        ("subscribe", json!({"example":{"request":true}})),
    ] {
        let list = |count| json!({field: vec![rule.clone(); count]}).to_string();
        assert!(serde_json::from_str::<Access>(&list(32)).is_ok(), "{field}");
        assert!(
            serde_json::from_str::<Access>(&list(33)).is_err(),
            "{field}"
        );
    }
    for (length, allowed) in [(128, true), (129, false)] {
        let raw = json!({"call":["x".repeat(length)]}).to_string();
        assert_eq!(serde_json::from_str::<Access>(&raw).is_ok(), allowed);
    }
}
