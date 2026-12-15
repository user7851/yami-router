use serde_json::json;

use super::*;

fn response(bytes: Vec<u8>) -> Value {
    serde_json::from_slice(&bytes).unwrap()
}

#[test]
fn reads_root_and_typed_addresses_with_canonical_escaping() {
    let mut state = SharedState::default();
    assert_eq!(
        response(read(&state.snapshot(), br#"{"addresses":[true]}"#).unwrap()),
        json!({"results":[{"status":"ok","value":{"router":{"subscriptions":{}}}}]})
    );
    write(
        &mut state,
        br##"{"edits":[{"address":{"app":true},"value":{"*":1,"#01":2,"~abc":3,"a.b":4,"":5,"0":6,"a*b":7,"array":[8]}}]}"##,
    )
    .unwrap();
    let bytes = read(
        &state.snapshot(),
        br##"{"addresses":[
            {"app":{"~*":true}},{"app":{"~#01":true}},{"app":{"~~abc":true}},
            {"app":{"a.b":true}},{"app":{"":true}},{"app":{"0":true}},{"app":{"a*b":true}},
            {"app":{"array":{"#0":true}}},{"app":{"array":{"0":true}}},
            {"app":{"array":{"*":true}}},{"app":{"#0":true}},
            {"app":{"array":{"#9999999999999999999999999999999":true}}},{"app":{"~*":true}}
        ]}"##,
    )
    .unwrap();
    assert_eq!(
        response(bytes),
        json!({"results":[
            {"status":"ok","value":1},{"status":"ok","value":2},{"status":"ok","value":3},
            {"status":"ok","value":4},{"status":"ok","value":5},{"status":"ok","value":6},
            {"status":"ok","value":7},{"status":"ok","value":8},{"status":"not_found"},
            {"status":"no_match"},{"status":"not_found"},{"status":"not_found"},
            {"status":"ok","value":1}
        ]})
    );
    let bytes = read(
        &state.snapshot(),
        br##"{"addresses":[
            false,null,[],1,"true",{},{"x":true,"y":true},{"x":false},
            {"~abc":true},{"~*not":true},{"#01":true},{"#":true},{"#+1":true},{"#-1":true},{"#\u0661":true}
        ]}"##,
    )
    .unwrap();
    assert_eq!(
        response(bytes)["results"].as_array().unwrap().as_slice(),
        vec![json!({"status":"invalid_address"}); 15]
    );
}

#[test]
fn rejects_invalid_json_before_validating_or_applying_a_batch() {
    let mut state = SharedState::default();
    for invalid in [
        br#"{"edits":[],"\u0065dits":[]}"#.as_slice(),
        br#"{"edits":[{"address":{"app":true},"value":1},{"value":{"x":true,"\u0078":false}}]}"#,
        br#"{"edits":[{"address":{"app":true,"\u0061pp":true},"value":1}]}"#,
        br#"{"edits":[{"value":{"$serde_json::private::Number":"2","$serde_json::private::Number":"3"}}]}"#,
        br#"{"edits":[{"address":{"app":true},"value":"\ud800"}]}"#,
        br#"{"edits":[{"address":{"app":true},"value":"\udc00"}]}"#,
        br#"{"edits":[{"address":{"app":true},"value":01}]}"#,
        br#"{"edits":[{"address":{"app":true},"value":1e}]}"#,
        br#"{"edits":[{"address":{"app":true},"value":true false}]}"#,
        br#"{"edits":[],}"#,
        br#"{"edits":[1,]}"#,
        br#"{"edits":[{}]} {}"#,
        b"{\"edits\":[{}]}\x0c",
        b"\xef\xbb\xbf{\"edits\":[{}]}",
        b"{\"edits\":[\"\xff\"]}",
    ] {
        assert_eq!(write(&mut state, invalid), Err(CommandError::InvalidJson), "{invalid:?}");
    }
    assert_eq!(
        state.snapshot().root(),
        &json!({"router":{"subscriptions":{}}})
    );
}

#[test]
fn separates_command_structure_and_edit_structure_errors() {
    let mut state = SharedState::default();
    for invalid in [
        b"null".as_slice(),
        b"[]",
        br#"{"edits":[]}"#,
        br#"{"edits":{},"other":0}"#,
        br#"{"edits":[{}],"other":0}"#,
        br#"{"other":[{}]}"#,
    ] {
        assert_eq!(
            write(&mut state, invalid),
            Err(CommandError::InvalidCommand)
        );
        assert_eq!(
            delete(&mut state, invalid),
            Err(CommandError::InvalidCommand)
        );
    }
    assert_eq!(
        read(&state.snapshot(), br#"{"addresses":[]}"#),
        Err(CommandError::InvalidCommand)
    );
    assert_eq!(
        response(write(&mut state, br#"{"edits":[null,{}, {"address":false},{"address":false,"data":null},{"address":false,"value":null},{"address":{"app":true},"value":null}]}"#).unwrap()),
        json!({"results":[{"status":"invalid_edit"},{"status":"invalid_edit"},{"status":"invalid_edit"},{"status":"invalid_edit"},{"status":"invalid_address"},{"status":"ok"}]})
    );
    assert_eq!(
        response(delete(&mut state, br#"{"edits":[{"address":false,"value":null},{"value":null},{"address":null},{"address":{"app":true}}]}"#).unwrap()),
        json!({"results":[{"status":"invalid_edit"},{"status":"invalid_edit"},{"status":"invalid_address"},{"status":"ok"}]})
    );
}

#[test]
fn preserves_integer_decimal_exponent_and_number_like_object() {
    let mut state = SharedState::default();
    write(&mut state, br#"{"edits":[{"address":{"app":true},"value":[9007199254740993,18446744073709551616000001,-18446744073709551616000001,1.012345678901234567890123,9e+999,7e-999,{"$serde_json::private::Number":"42"},"9007199254740993",{"\ud83d\ude00":0,"\u00e9":1,"e\u0301":2}]}]}"#).unwrap();
    let bytes = read(&state.snapshot(), br#"{"addresses":[{"app":true}]}"#).unwrap();
    assert_eq!(
        std::str::from_utf8(&bytes).unwrap(),
        r#"{"results":[{"status":"ok","value":[9007199254740993,18446744073709551616000001,-18446744073709551616000001,1.012345678901234567890123,9e+999,7e-999,{"$serde_json::private::Number":"42"},"9007199254740993",{"é":2,"é":1,"😀":0}]}]}"#
    );
}

#[test]
fn wildcard_projection_keeps_array_lengths_whole_branches_and_selected_nulls() {
    let mut state = SharedState::default();
    write(
        &mut state,
        br##"{"edits":[{"address":{"rows":true},"value":{
        "\u00e9":[0,9007199254740993,2],"Z":[0,{"whole":[1,2]},2],"~meta":[0,null,2],
        "#0":[0,null],"*":[0,null,2,3],"absent":[0],"wrong":{"1":true}
    }}]}"##,
    )
    .unwrap();
    let bytes = read(
        &state.snapshot(),
        br##"{"addresses":[
        {"rows":{"*":{"#1":true}}},{"rows":{"~*":{"#1":true}}},{"rows":{"absent":{"#1":true}}}
    ]}"##,
    )
    .unwrap();
    assert_eq!(
        response(bytes),
        json!({"results":[
            {"status":"ok","value":{"rows":{
                "*":[null,null,null,null],"#0":[null,null],"Z":[null,{"whole":[1,2]},null],
                "~meta":[null,null,null],"é":[null,9007199254740993u64,null]
            }},"paths":[
                {"rows":{"~#0":{"#1":true}}},{"rows":{"~*":{"#1":true}}},
                {"rows":{"Z":{"#1":true}}},{"rows":{"~~meta":{"#1":true}}},{"rows":{"é":{"#1":true}}}
            ]},
            {"status":"ok","value":null},{"status":"not_found"}
        ]})
    );
}

#[test]
fn batch_commits_valid_edits_in_order_and_keeps_snapshot() {
    let mut state = SharedState::default();
    let before = state.snapshot();
    let result = write(
        &mut state,
        br##"{"edits":[
        {"address":{"app":true},"value":{"a":[],"b":1}},
        {"address":{"app":{"a":{"x":true}}},"value":0},
        {"address":{"app":{"*":true}},"value":0},
        {"address":{"app":{"a":{"#9999999999999999999999":true}}},"value":0},
        {"address":{"app":true},"value":{"a":{"x":null}}},
        {"address":{"app":{"a":{"y":true}}},"value":2},
        {"address":{"router":true},"value":{"other":0}},
        {"address":{"router":{"other":true}},"value":0}
    ]}"##,
    )
    .unwrap();
    assert_eq!(
        response(result),
        json!({"results":[{"status":"ok"},{"status":"type_conflict"},{"status":"invalid_address"},{"status":"invalid_address"},{"status":"ok"},{"status":"ok"},{"status":"protected_path"},{"status":"ok"}]})
    );
    assert_eq!(before.root(), &json!({"router":{"subscriptions":{}}}));
    assert_eq!(
        state.snapshot().root(),
        &json!({"app":{"a":{"x":null,"y":2},"b":1},"router":{"subscriptions":{},"other":0}})
    );
}

#[test]
fn mixed_protected_delete_is_atomic_but_does_not_stop_other_edits() {
    let mut state = SharedState::default();
    write(
        &mut state,
        br#"{"edits":[{"address":{"app":{"subscriptions":true}},"value":{"other":0}}]}"#,
    )
    .unwrap();
    let result = delete(
        &mut state,
        br##"{"edits":[
        {"address":{"*":{"subscriptions":true}}},
        {"address":{"*":{"subscriptions":{"other":true}}}},
        {"address":{"app":{"subscriptions":{"other":true}}}},
        {"address":{"*":{"subscriptions":{"other":true}}}},
        {"address":{"app":{"#9999999999999999999999":true}}},
        {"address":{"router":{"subscriptions":{"absent":true}}}}
    ]}"##,
    )
    .unwrap();
    assert_eq!(
        response(result),
        json!({"results":[{"status":"protected_path"},{"status":"ok"},{"status":"not_found"},{"status":"no_match"},{"status":"invalid_address"},{"status":"protected_path"}]})
    );
    assert_eq!(
        state.snapshot().root(),
        &json!({"app":{"subscriptions":{}},"router":{"subscriptions":{}}})
    );
}

#[test]
fn reports_depth_limit_as_resource_exhausted() {
    let snapshot = SharedState::default().snapshot();
    let at_limit = format!(
        r#"{{"addresses":[{}true{}]}}"#,
        "[".repeat(125),
        "]".repeat(125)
    );
    assert_eq!(
        response(read(&snapshot, at_limit.as_bytes()).unwrap()),
        json!({"results":[{"status":"invalid_address"}]})
    );
    let over_limit = format!(
        r#"{{"addresses":[{}true{}]}}"#,
        "[".repeat(126),
        "]".repeat(126)
    );
    assert_eq!(
        read(&snapshot, over_limit.as_bytes()),
        Err(CommandError::ResourceExhausted)
    );
}
