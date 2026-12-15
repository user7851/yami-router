use serde_json::json;

use super::{
    Change::*,
    ChangeError,
    ChangeStatus::{NoChange, NotFound, Ok as Changed},
    CommandError, Routing, Session,
};

fn names(recipients: &[Session]) -> Vec<&str> {
    recipients.iter().map(Session::participant).collect()
}

#[test]
fn changes_use_structural_equality_and_replace_atomically() {
    let mut routing = Routing::default();
    let session = routing.connect("module").unwrap();
    let old = br#"{"tool":true}"#;
    let same = br#" { "t\u006fol" : true } "#;
    let new = br#"{"other":true}"#;
    assert_eq!(routing.change(&session, Add(old)), Ok(Changed));
    assert_eq!(routing.change(&session, Add(same)), Ok(NoChange));
    assert_eq!(
        routing.change(&session, Replace { old, new: same }),
        Ok(NoChange)
    );

    assert_eq!(
        routing.change(&session, Replace { old, new: b"false" }),
        Err(ChangeError::InvalidAddress)
    );
    assert_eq!(
        routing.change(&session, Replace { old: b"false", new }),
        Err(ChangeError::InvalidAddress)
    );
    assert_eq!(
        routing.change(
            &session,
            Replace {
                old: new,
                new: b"false"
            }
        ),
        Err(ChangeError::InvalidAddress)
    );
    assert_eq!(routing.subscriptions(), json!({"module":[{"tool":true}]}));
    assert_eq!(routing.change(&session, Add(new)), Ok(Changed));
    assert_eq!(
        routing.change(&session, Replace { old: same, new }),
        Ok(Changed)
    );
    assert_eq!(routing.subscriptions(), json!({"module":[{"other":true}]}));
    assert!(
        routing
            .route(br#"{"tool":null}"#)
            .unwrap()
            .recipients
            .is_empty()
    );
    assert_eq!(routing.change(&session, Replace { old, new }), Ok(NotFound));
    assert_eq!(routing.change(&session, Remove(old)), Ok(NotFound));
    assert_eq!(
        routing.change(&session, Remove(br#"{"\u006fther":true}"#)),
        Ok(Changed)
    );
    assert_eq!(routing.subscriptions(), json!({}));
    assert_eq!(routing.change(&session, Add(old)), Ok(Changed));
    assert_eq!(routing.change(&session, Replace { old, new }), Ok(Changed));
    assert_eq!(routing.subscriptions(), json!({"module":[{"other":true}]}));
}

#[test]
fn overlapping_matches_route_once_and_preserve_all_original_bytes() {
    let mut routing = Routing::default();
    let sender = routing.connect("sender").unwrap();
    let observer = routing.connect("observer").unwrap();
    let unmatched = routing.connect("unmatched").unwrap();
    routing.connect("empty").unwrap();
    let exact = br#"{"tool":{"call":{"OS":true}}}"#;
    let wildcard = br#"{"tool":{"*":{"OS":true}}}"#;
    assert_eq!(routing.change(&sender, Add(exact)), Ok(Changed));
    assert_eq!(routing.change(&sender, Add(wildcard)), Ok(Changed));
    assert_eq!(routing.change(&observer, Add(b"true")), Ok(Changed));
    assert_eq!(
        routing.change(&unmatched, Add(br#"{"missing":true}"#)),
        Ok(Changed)
    );

    let original = b" \r\n{\"context\":9007199254740993, \"tool\": {\"call\": {\"OS\":null,\"args\":[\"\\u0078\"]}}}\t";
    let publication = routing.route(original).unwrap();
    assert_eq!(publication.json, original);
    assert_eq!(publication.json.as_ptr(), original.as_ptr());
    assert_eq!(names(&publication.recipients), ["observer", "sender"]);

    assert_eq!(
        names(&routing.route(b"null").unwrap().recipients),
        ["observer"]
    );
    assert_eq!(routing.change(&observer, Remove(b"true")), Ok(Changed));
    for json in [
        br#"{"tool":{"call":{"details":{"OS":null}}}}"#.as_slice(),
        br#"{"tool":[{"OS":null}]}"#,
        br#"{"tool":{}}"#,
        b"false",
    ] {
        assert!(routing.route(json).unwrap().recipients.is_empty());
    }
}

#[test]
fn literal_steps_and_array_indices_are_type_specific() {
    let mut routing = Routing::default();
    for (name, selector) in [
        ("star", br#"{"~*":true}"#.as_slice()),
        ("hash", br#"{"~#0":true}"#),
        ("tilde", br#"{"~~key":true}"#),
        ("dot", br#"{"a.b":true}"#),
        ("digit", br#"{"0":true}"#),
        ("empty", br#"{"":true}"#),
        ("index", br##"{"#0":true}"##),
        ("wildcard", br#"{"*":true}"#),
    ] {
        let session = routing.connect(name).unwrap();
        assert_eq!(routing.change(&session, Add(selector)), Ok(Changed));
    }
    for (document, expected) in [
        (br#"{"*":null}"#.as_slice(), "star"),
        (br##"{"#0":null}"##, "hash"),
        (br#"{"~key":null}"#, "tilde"),
        (br#"{"a.b":null}"#, "dot"),
        (br#"{"0":null}"#, "digit"),
        (br#"{"":null}"#, "empty"),
    ] {
        assert_eq!(
            names(&routing.route(document).unwrap().recipients),
            [expected, "wildcard"]
        );
    }
    assert_eq!(
        names(&routing.route(b"[null]").unwrap().recipients),
        ["index"]
    );
    assert!(routing.route(b"[]").unwrap().recipients.is_empty());
}

#[test]
fn mirror_sorts_by_step_strings_and_preserves_distinct_overflowing_indices() {
    let mut routing = Routing::default();
    let session = routing.connect("a").unwrap();
    let another = routing.connect("z").unwrap();
    assert_eq!(routing.change(&another, Add(b"true")), Ok(Changed));
    for selector in [
        br#"{"~*":true}"#.as_slice(),
        br#"{"tool":{"*":true}}"#,
        br#"{"tool":true}"#,
        br##"{"#9999999999999999999999999999998":true}"##,
        br##"{"#9999999999999999999999999999999":true}"##,
        br##"{"#2":true}"##,
        br##"{"#10":true}"##,
        br#"{"*":true}"#,
        b"true",
    ] {
        assert_eq!(routing.change(&session, Add(selector)), Ok(Changed));
    }
    assert_eq!(
        routing.subscriptions(),
        json!({"a":[
            true, {"#10":true}, {"#2":true},
            {"#9999999999999999999999999999998":true},
            {"#9999999999999999999999999999999":true},
            {"*":true}, {"tool":true}, {"tool":{"*":true}}, {"~*":true}
        ], "z":[true]})
    );
    assert_eq!(routing.change(&session, Remove(b"true")), Ok(Changed));
    assert_eq!(names(&routing.route(b"[null]").unwrap().recipients), ["z"]);
}

#[test]
fn reconnect_does_not_inherit_subscriptions_or_accept_stale_cleanup() {
    let mut routing = Routing::default();
    let old = routing.connect("module").unwrap();
    let other = routing.connect("other").unwrap();
    assert!(routing.connect("module").is_none());
    assert_eq!(routing.change(&old, Add(b"true")), Ok(Changed));
    assert_eq!(routing.change(&other, Add(b"true")), Ok(Changed));
    let selected = routing.route(b"null").unwrap().recipients;
    assert!(selected[0].is_same(&old));

    assert!(routing.disconnect(&old.clone()));
    assert_eq!(routing.subscriptions(), json!({"other":[true]}));
    let current = routing.connect("module").unwrap();
    assert!(!selected[0].is_same(&current));
    assert_eq!(
        names(&routing.route(b"null").unwrap().recipients),
        ["other"]
    );
    assert_eq!(routing.change(&current, Add(b"true")), Ok(Changed));
    assert!(!routing.disconnect(&old));
    assert_eq!(
        routing.change(&old, Remove(b"true")),
        Err(ChangeError::InactiveSession)
    );
    assert_eq!(
        routing.subscriptions(),
        json!({"module":[true],"other":[true]})
    );
    let selected = routing.route(b"null").unwrap().recipients;
    assert!(selected[0].is_same(&current));
    assert!(selected[1].is_same(&other));
}

#[test]
fn publications_and_changes_share_strict_json_validation() {
    let mut routing = Routing::default();
    let session = routing.connect("module").unwrap();
    let old = br#"{"x":true}"#;
    assert_eq!(routing.change(&session, Add(old)), Ok(Changed));
    for invalid in [
        br#"{"x":true,"\u0078":true}"#.as_slice(),
        br#"{"\uD800":true}"#,
        b"\xef\xbb\xbftrue",
        b"\xff",
        b"true null",
    ] {
        assert_eq!(
            routing.route(invalid).unwrap_err(),
            CommandError::InvalidJson
        );
        assert_eq!(
            routing.change(&session, Replace { old, new: invalid }),
            Err(ChangeError::Document(CommandError::InvalidJson))
        );
    }
    for invalid in [
        br##"{"#01":true}"##.as_slice(),
        br#"{"~key":true}"#,
        b"{}",
        b"null",
    ] {
        assert_eq!(
            routing.change(&session, Add(invalid)),
            Err(ChangeError::InvalidAddress)
        );
    }
    assert_eq!(routing.subscriptions(), json!({"module":[{"x":true}]}));
}
