use super::*;
use serde::Deserialize;

fn json_equal_budgeted_for_test(left: &Value, right: &Value) -> bool {
    let mut budget = u64::MAX;
    json_equal_budgeted(left, right, &mut budget, None).unwrap()
}

#[derive(Deserialize)]
struct Vector {
    id: String,
    schema: serde_json::Value,
    payload: String,
    expect: String,
    #[serde(default)]
    limits: Option<std::collections::HashMap<String, u64>>,
    #[serde(default)]
    resource_expect: Option<String>,
}

#[test]
fn deterministic_parser_and_admission_robustness_fuzz() {
    let mut state = 0xa076_1d64_78bd_642f_u64;
    let seeds: [&[u8]; 5] = [
        br#"null"#,
        r#"[1,true,null,{"x":"é😀"}]"#.as_bytes(),
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"null"}"#,
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"array","items":{"type":"integer"},"uniqueItems":true}"#,
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"x":{"type":"string"}},"additionalProperties":false}"#,
    ];
    for case in 0..65_536 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let mut bytes = seeds[(case as usize) % seeds.len()].to_vec();
        let mutation_count = (state as usize % 4) + 1;
        for _ in 0..mutation_count {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let index = state as usize % bytes.len();
            match (state >> 8) % 3 {
                0 => bytes[index] = state as u8,
                1 => bytes.insert(index, state as u8),
                _ => {
                    bytes.remove(index);
                    if bytes.is_empty() {
                        bytes.push(state as u8);
                    }
                }
            }
        }
        let payload = br#"{"x":"test","unused":1}"#;
        let result = std::panic::catch_unwind(|| {
            let parsed = parse_json(&bytes, 128, 16);
            let schema = CompiledSchema::compile("fuzz", &bytes, &Limits::default());
            if let Ok(schema) = schema {
                let _ = schema.validate(payload, &Limits::default());
            }
            parsed
        });
        assert!(
            result.is_ok(),
            "unexpected panic for deterministic mutation {case}"
        );
    }
}

#[test]
fn strict_parser_rejects_duplicate_and_trailing() {
    assert_eq!(
        parse_json(br#"{"x":1,"x":2}"#, 1024, 8).unwrap_err().class,
        ErrorClass::Syntax
    );
    assert_eq!(
        parse_json(b"null false", 1024, 8).unwrap_err().class,
        ErrorClass::Syntax
    );
    assert_eq!(
        parse_json(&[0xff], 1024, 8).unwrap_err().class,
        ErrorClass::Syntax
    );
    assert_eq!(
        parse_json(b"[[0]]", 1024, 1).unwrap_err().class,
        ErrorClass::ResourceExhausted
    );
    assert_eq!(
        parse_json(b"1e9999", 1024, 8).unwrap_err().class,
        ErrorClass::Syntax
    );
    assert!(parse_json(b"5e-324", 1024, 8).is_ok());
    assert!(parse_json(b"9007199254740991", 1024, 8).is_ok());
    for rejected in [
        b"1e309".as_slice(),
        b"1e-9999",
        b"9007199254740992",
        b"1e10001",
    ] {
        assert_eq!(
            parse_json(rejected, 1024, 8).unwrap_err().class,
            ErrorClass::Syntax
        );
    }
    let rounded = parse_json(b"333333333.33333329", 1024, 8).unwrap();
    assert_eq!(rounded, parse_json(b"333333333.3333333", 1024, 8).unwrap());
    assert_eq!(
        parse_json(b"-0.0", 1024, 8).unwrap(),
        parse_json(b"0", 1024, 8).unwrap()
    );
    for (token, expected) in [
        (b"1e10000".as_slice(), "numeric_non_finite"),
        (b"1e-10000".as_slice(), "numeric_underflow"),
        (b"1e10001".as_slice(), "numeric_non_finite"),
        (b"1e-10001".as_slice(), "numeric_underflow"),
    ] {
        assert_eq!(parse_json(token, 1024, 8).unwrap_err().code, expected);
    }
    let pair_unique = CompiledSchema::compile(
        "binary64-unique",
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"array","items":{"type":"number"},"uniqueItems":true}"#,
        &Limits::default(),
    )
    .unwrap();
    assert!(pair_unique
        .validate(
            b"[333333333.33333329,333333333.3333333]",
            &Limits::default()
        )
        .is_err());
    assert!(pair_unique
        .validate(b"[333333333.3333333,333333333.3333334]", &Limits::default())
        .is_ok());
    let integer_schema = CompiledSchema::compile(
        "safe-integer",
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"integer"}"#,
        &Limits::default(),
    )
    .unwrap();
    assert!(integer_schema
        .validate(b"9007199254740991", &Limits::default())
        .is_ok());
    assert_eq!(
        integer_schema
            .validate(b"9007199254740992", &Limits::default())
            .unwrap_err()
            .class,
        ErrorClass::Syntax
    );
    let private_key = parse_json(
        br#"{"$serde_json::private::Number":"ordinary text"}"#,
        1024,
        8,
    )
    .unwrap();
    assert_eq!(private_key["$serde_json::private::Number"], "ordinary text");
    let private_number_key = parse_json(br#"{"$serde_json::private::Number":5}"#, 1024, 8).unwrap();
    assert_eq!(private_number_key["$serde_json::private::Number"], 5);
    let marker_collision =
        parse_json(br#"["$router-json-schema-number-0",1.25]"#, 1024, 8).unwrap();
    assert_eq!(marker_collision[0], "$router-json-schema-number-0");
    assert_eq!(marker_collision[1].as_number().unwrap().to_string(), "1.25");
    assert_eq!(
        parse_json(br#"{"n":1e9999}"#, 1024, 8).unwrap_err().class,
        ErrorClass::Syntax
    );
    let non_schema = CompiledSchema::compile(
        "dialect",
        br#"{"$schema":"https://json-schema.org/draft/2019-09/schema","type":"null"}"#,
        &Limits::default(),
    );
    assert_eq!(non_schema.unwrap_err().code, "unsupported_dialect");
    assert!(CompiledSchema::compile(
        "dialect",
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"null"}"#,
        &Limits::default()
    )
    .is_ok());
    assert_eq!(
        CompiledSchema::compile("missing-dialect", br#"{"type":"null"}"#, &Limits::default())
            .unwrap_err()
            .code,
        "unsupported_dialect"
    );
    for invalid in [b"01".as_slice(), b"1.", b"1e", b"+1", b"NaN", b"Infinity"] {
        assert_eq!(
            parse_json(invalid, 1024, 8).unwrap_err().class,
            ErrorClass::Syntax
        );
    }
}

#[test]
fn binary64_numeric_boundaries_and_integer_type() {
    let vectors: serde_json::Value =
        serde_json::from_str(include_str!("../fixtures/numeric-vectors.json")).unwrap();
    let mut checked = 0;
    for vector in vectors["numericVectors"].as_array().unwrap() {
        let id = vector["id"].as_str().unwrap();
        let tokens: Vec<&str> = vector["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .map(|token| token.as_str().unwrap())
            .collect();
        let values: Vec<Result<Value, ValidationError>> = tokens
            .iter()
            .map(|token| parse_json(token.as_bytes(), 1024, 8))
            .collect();
        let accepted = values.iter().all(Result::is_ok);
        assert_eq!(accepted, vector["accept"].as_bool().unwrap(), "{id}");
        if accepted {
            if let Some(same_value) = vector.get("sameValue").and_then(Value::as_bool) {
                assert_eq!(
                    json_equal_budgeted_for_test(
                        values[0].as_ref().unwrap(),
                        values[1].as_ref().unwrap(),
                    ),
                    same_value,
                    "{id}"
                );
            }
            if let Some(canonical) = vector.get("canonical").and_then(Value::as_str) {
                assert_eq!(
                    binary64_value(values[0].as_ref().unwrap().as_number().unwrap()).to_string(),
                    canonical
                );
            }
        }
        checked += 1;
    }
    assert_eq!(checked, 12);
    for (token, expected) in [
        ("5e-324", "5e-324"),
        ("-5e-324", "-5e-324"),
        ("1.7976931348623157e308", "1.7976931348623157e+308"),
        ("-1.7976931348623157e308", "-1.7976931348623157e+308"),
        ("295147905179352830000", "295147905179352830000"),
        ("9.999999999999997e22", "9.999999999999997e+22"),
        ("1e23", "1e+23"),
        ("1.0000000000000001e23", "1.0000000000000001e+23"),
        ("999999999999999700000", "999999999999999700000"),
        ("999999999999999900000", "999999999999999900000"),
        ("1e21", "1e+21"),
        ("9.999999999999997e-7", "9.999999999999997e-7"),
        ("0.000001", "0.000001"),
        ("333333333.3333332", "333333333.3333332"),
        ("333333333.33333325", "333333333.33333325"),
        ("333333333.3333333", "333333333.3333333"),
        ("333333333.3333334", "333333333.3333334"),
        ("333333333.33333343", "333333333.33333343"),
        ("-0.0000033333333333333333", "-0.0000033333333333333333"),
        ("1424953923781206.2", "1424953923781206.2"),
    ] {
        let value = Value::Number(Number::from_f64(token.parse().unwrap()).unwrap());
        let canonical = serde_json_canonicalizer::to_string(&value).unwrap();
        assert_eq!(canonical, expected, "RFC 8785 Appendix B token {token}");
    }
    let shared: serde_json::Value =
        serde_json::from_str(include_str!("../fixtures/shared-vectors.json")).unwrap();
    let mut shared_checks = 0;
    for vector in shared["vectors"].as_array().unwrap() {
        let id = vector["id"].as_str().unwrap();
        let mut schema_value = vector["schema"].clone();
        if schema_value.is_object() {
            schema_value["$schema"] =
                Value::String("https://json-schema.org/draft/2020-12/schema".to_owned());
        }
        if vector.get("schemaValid").and_then(Value::as_bool) == Some(false) {
            assert!(
                CompiledSchema::compile(
                    "shared",
                    serde_json::to_string(&schema_value).unwrap().as_bytes(),
                    &Limits::default()
                )
                .is_err(),
                "{id}"
            );
            continue;
        }
        let schema_text = serde_json::to_string(&schema_value).unwrap();
        let compiled =
            CompiledSchema::compile("shared", schema_text.as_bytes(), &Limits::default());
        let Ok(compiled) = compiled else {
            panic!(
                "shared vector schema failed: {id}: {:?}",
                compiled.unwrap_err()
            );
        };
        for instance in vector["instances"].as_array().unwrap() {
            let payload = serde_json::to_string(&instance["value"]).unwrap();
            assert_eq!(
                compiled
                    .validate(payload.as_bytes(), &Limits::default())
                    .is_ok(),
                instance["valid"].as_bool().unwrap(),
                "{id}"
            );
            shared_checks += 1;
        }
    }
    assert_eq!(shared_checks, 28);
    let limits = Limits::default();
    let schema = CompiledSchema::compile(
        "n",
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"number","minimum":0.3,"maximum":0.3}"#,
        &limits,
    )
    .unwrap();
    assert!(schema.validate(b"3e-1", &limits).is_ok());
    let enum_numbers = CompiledSchema::compile(
        "enum",
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"number","enum":[1]}"#,
        &limits,
    )
    .unwrap();
    assert!(enum_numbers.validate(b"1.0", &limits).is_ok());
    assert!(schema.validate(b"0.3000000000000000001", &limits).is_ok());

    let numeric_enum = CompiledSchema::compile(
        "numeric-enum",
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"number","enum":[1]}"#,
        &limits,
    )
    .unwrap();
    for equivalent in [b"1".as_slice(), b"1.0", b"1e0", b"0.1e1"] {
        assert!(numeric_enum.validate(equivalent, &limits).is_ok());
    }

    let canonical_schema_a = CompiledSchema::compile(
        "canonical-a",
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"number","const":1.0}"#,
        &limits,
    )
    .unwrap();
    let canonical_schema_b = CompiledSchema::compile(
        "canonical-b",
        br#"{ "const" : 1e0, "type":"number", "$schema":"https://json-schema.org/draft/2020-12/schema" }"#,
        &limits,
    )
    .unwrap();
    assert_eq!(canonical_schema_a.digest, canonical_schema_b.digest);

    let signed_zero_schema = CompiledSchema::compile(
        "signed-zero",
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"number","const":0}"#,
        &limits,
    )
    .unwrap();
    for zero in [b"0".as_slice(), b"-0", b"0.0", b"-0.0", b"0e-12"] {
        assert!(signed_zero_schema.validate(zero, &limits).is_ok());
    }
    let negative_zero = CompiledSchema::compile(
        "zero",
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"integer","minimum":0,"maximum":0}"#,
        &limits,
    )
    .unwrap();
    assert!(negative_zero.validate(b"-0.0", &limits).is_ok());
    assert_eq!(
        CompiledSchema::compile("huge", br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"number","minimum":1e9999}"#, &limits)
            .unwrap_err()
            .class,
        ErrorClass::Syntax
    );
    let negative_exp =
        CompiledSchema::compile("small", br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"number","maximum":-1e-100}"#, &limits)
            .unwrap();
    assert!(negative_exp.validate(b"-1e-100", &limits).is_ok());
    assert!(negative_exp.validate(b"0", &limits).is_err());
    let exclusive = CompiledSchema::compile(
        "exclusive",
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"number","exclusiveMinimum":0.3,"exclusiveMaximum":0.5}"#,
        &limits,
    )
    .unwrap();
    assert!(exclusive.validate(b"0.3", &limits).is_err());
    assert!(exclusive.validate(b"0.4", &limits).is_ok());
    assert!(exclusive.validate(b"0.5", &limits).is_err());
    let exp = CompiledSchema::compile(
        "exp",
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"number","minimum":1000,"maximum":1000}"#,
        &limits,
    )
    .unwrap();
    assert!(exp.validate(b"1e3", &limits).is_ok());
    assert!(exp.validate(b"999.999999999999999999", &limits).is_ok());
    let integer = CompiledSchema::compile(
        "i",
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"integer"}"#,
        &limits,
    )
    .unwrap();
    assert!(integer.validate(b"1.0", &limits).is_ok());
    assert!(integer.validate(b"1.01", &limits).is_err());
    assert!(integer.validate(b"1e3", &limits).is_ok());
    assert!(integer.validate(b"1e-3", &limits).is_err());
}

#[test]
fn golden_vectors() {
    let vectors: Vec<Vector> =
        serde_json::from_str(include_str!("../fixtures/vectors.json")).unwrap();
    for vector in vectors {
        let mut limits = Limits::default();
        if let Some(overrides) = &vector.limits {
            for (key, value) in overrides {
                match key.as_str() {
                    "schema_bytes" => limits.schema_bytes = *value as usize,
                    "payload_bytes" => limits.payload_bytes = *value as usize,
                    "schema_depth" => limits.schema_depth = *value as usize,
                    "payload_depth" => limits.payload_depth = *value as usize,
                    "schema_nodes" => limits.schema_nodes = *value as usize,
                    "validation_work" => limits.validation_work = *value,
                    _ => panic!("unknown limits override: {}", key),
                }
            }
        }
        let result = if vector.schema.is_string() {
            CompiledSchema::compile(
                vector.id.clone(),
                vector.schema.as_str().unwrap().as_bytes(),
                &limits,
            )
            .and_then(|schema| {
                schema
                    .validate(vector.payload.as_bytes(), &limits)
                    .map(|_| ())
            })
        } else {
            parse_json(vector.payload.as_bytes(), 1024, 8).map(|_| ())
        };
        let expected = match vector.resource_expect.as_deref().unwrap_or(&vector.expect) {
            "accept" => None,
            "invalid_schema" => Some(ErrorClass::InvalidSchema),
            "invalid_payload" => Some(ErrorClass::InvalidPayload),
            "syntax" => Some(ErrorClass::Syntax),
            "resource_exhausted" => Some(ErrorClass::ResourceExhausted),
            _ => panic!("unknown fixture class"),
        };
        match (result, expected) {
            (Ok(()), None) => {}
            (Err(err), Some(class)) => assert_eq!(err.class, class, "{}", vector.id),
            (other, expected) => panic!(
                "{}: got {:?}, expected {:?}",
                vector.id,
                other.err().map(|e| e.class),
                expected
            ),
        }
    }
}

#[test]
fn reference_targets_share_the_schema_node_budget() {
    let schema = br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"v":{"$ref":"#/$defs/value"}},"additionalProperties":false,"$defs":{"value":{"type":"object","properties":{"x":{"type":"integer"}},"additionalProperties":false}}}"##;
    for (node_limit, should_compile) in [(3, false), (4, true)] {
        let limits = Limits {
            schema_nodes: node_limit,
            ..Limits::default()
        };
        let result = CompiledSchema::compile("nodes", schema, &limits);
        assert_eq!(result.is_ok(), should_compile, "schema_nodes={node_limit}");
        if let Err(error) = result {
            assert_eq!(error.code, "schema_node_limit");
        }
    }

    let out_of_tree_target = br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"v":{"$ref":"#/const"}},"additionalProperties":false,"const":{"type":"object","properties":{"x":{"type":"null"}},"additionalProperties":false}}"##;
    for (node_limit, should_compile) in [(3, false), (4, true)] {
        let limits = Limits {
            schema_nodes: node_limit,
            ..Limits::default()
        };
        let result = CompiledSchema::compile("out-of-tree", out_of_tree_target, &limits);
        assert_eq!(result.is_ok(), should_compile, "schema_nodes={node_limit}");
    }

    let overlapping_targets = br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"a":{"$ref":"#/const"},"b":{"$ref":"#/const/properties/x"}},"additionalProperties":false,"const":{"type":"object","properties":{"x":{"type":"null"}},"additionalProperties":false}}"##;
    for (node_limit, should_compile) in [(4, false), (5, true)] {
        let limits = Limits {
            schema_nodes: node_limit,
            ..Limits::default()
        };
        let result = CompiledSchema::compile("overlap", overlapping_targets, &limits);
        assert_eq!(result.is_ok(), should_compile, "schema_nodes={node_limit}");
    }
}

#[test]
fn generated_keyword_combinations_and_validation_work_boundaries() {
    let mut state = 0x243f_6a88_85a3_08d3_u64;
    for case in 0..256 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let selector = (state % 7) as usize;
        let (ty, value, keyword) = match selector {
            0 => ("null", Value::Null, serde_json::json!({})),
            1 => (
                "boolean",
                Value::Bool(state & 1 == 0),
                serde_json::json!({}),
            ),
            2 => {
                let integer = ((state >> 8) % 101) as i64 - 50;
                (
                    "integer",
                    Value::Number(integer.into()),
                    serde_json::json!({"minimum":-50,"maximum":50,"enum":[integer]}),
                )
            }
            3 => {
                let number = ((state >> 8) % 101) as i64 - 50;
                (
                    "number",
                    Value::Number(number.into()),
                    serde_json::json!({"minimum":-50,"maximum":50,"const":number}),
                )
            }
            4 => {
                let text = format!("s{}", state % 10);
                (
                    "string",
                    Value::String(text),
                    serde_json::json!({"minLength":2,"maxLength":2}),
                )
            }
            5 => {
                let items = serde_json::json!({"type":"integer","minimum":0,"maximum":9});
                let first = (state >> 8) % 10;
                let second = (first + 1 + ((state >> 16) % 9)) % 10;
                (
                    "array",
                    serde_json::json!([first, second]),
                    serde_json::json!({"items":items,"minItems":2,"maxItems":2,"uniqueItems":true}),
                )
            }
            _ => {
                let props = serde_json::json!({"v":{"type":"integer","minimum":0,"maximum":9}});
                (
                    "object",
                    serde_json::json!({"v":((state >> 8) % 10)}),
                    serde_json::json!({"properties":props,"required":["v"],"additionalProperties":false,"minProperties":1,"maxProperties":1}),
                )
            }
        };
        let mut schema_doc = serde_json::json!({
            "$schema":"https://json-schema.org/draft/2020-12/schema",
            "type":ty,
        });
        for (key, value) in keyword.as_object().unwrap() {
            schema_doc[key] = value.clone();
        }
        let schema_bytes = serde_json::to_vec(&schema_doc).unwrap();
        let payload = serde_json::to_vec(&value).unwrap();
        let outcome = std::panic::catch_unwind(|| {
            let generous = Limits {
                validation_work: 100_000,
                deadline: Duration::from_secs(5),
                ..Limits::default()
            };
            let compiled =
                CompiledSchema::compile("generated-combination", &schema_bytes, &generous).unwrap();
            compiled.validate(&payload, &generous).unwrap();
            let mut low = 1u64;
            let mut high = generous.validation_work;
            while low < high {
                let mid = low + (high - low) / 2;
                let limits = Limits {
                    validation_work: mid,
                    deadline: Duration::from_secs(5),
                    ..Limits::default()
                };
                if compiled.validate(&payload, &limits).is_ok() {
                    high = mid;
                } else {
                    low = mid + 1;
                }
            }
            let exact = Limits {
                validation_work: low,
                deadline: Duration::from_secs(5),
                ..Limits::default()
            };
            compiled.validate(&payload, &exact).unwrap();
            let below = Limits {
                validation_work: low - 1,
                deadline: Duration::from_secs(5),
                ..Limits::default()
            };
            assert_eq!(
                compiled.validate(&payload, &below).unwrap_err().class,
                ErrorClass::ResourceExhausted
            );
            low
        });
        assert!(outcome.is_ok(), "valid generated combination {case} ({ty})");
    }
}

#[test]
fn ref_pointer_target_graph_budget_matrix() {
    let schemas: [(&str, &[u8]); 4] = [
        (
            "typed-target-descendant",
            br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"v":{"$ref":"#/$defs/outer/properties/leaf"}},"additionalProperties":false,"$defs":{"outer":{"type":"object","properties":{"leaf":{"type":"string"}},"additionalProperties":false}}}"##,
        ),
        (
            "shared-target",
            br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"a":{"$ref":"#/$defs/value"},"b":{"$ref":"#/$defs/value"}},"additionalProperties":false,"$defs":{"value":{"type":"array","items":{"type":"integer"}}}}"##,
        ),
        (
            "overlapping-pointer-targets",
            br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"a":{"$ref":"#/$defs/group"},"b":{"$ref":"#/$defs/group/properties/leaf"}},"additionalProperties":false,"$defs":{"group":{"type":"object","properties":{"leaf":{"type":"string"}},"additionalProperties":false}}}"##,
        ),
        (
            "deep-definition-pointer",
            br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"v":{"$ref":"#/$defs/a/properties/b/properties/c"}},"additionalProperties":false,"$defs":{"a":{"type":"object","properties":{"b":{"type":"object","properties":{"c":{"type":"integer","minimum":0}},"additionalProperties":false}},"additionalProperties":false}}}"##,
        ),
    ];
    for (id, bytes) in schemas {
        let mut results = Vec::new();
        for limit in 0..=32 {
            let limits = Limits {
                schema_nodes: limit,
                ..Limits::default()
            };
            results.push(CompiledSchema::compile(id, bytes, &limits).is_ok());
        }
        let minimum = results.iter().position(|ok| *ok).expect(id);
        assert!(
            results[minimum..].iter().all(|ok| *ok),
            "monotonic schema_nodes for {id}"
        );
        for (limit, success) in results.into_iter().enumerate() {
            assert_eq!(
                success,
                limit >= minimum,
                "{id}, schema_nodes={limit}, minimum={minimum}"
            );
        }
    }
}

#[test]
fn keyword_boundary_and_type_matrix() {
    let limits = Limits::default();
    let cases: [(&str, &str, &str, &str); 7] = [
        ("object", "{}", "{\"a\":null}", "{\"type\":\"object\",\"properties\":{},\"additionalProperties\":true,\"minProperties\":0,\"maxProperties\":0}"),
        ("array", "[]", "[null]", "{\"type\":\"array\",\"items\":{\"type\":\"null\"},\"minItems\":0,\"maxItems\":0}"),
        ("string", "\"\"", "\"a\"", "{\"type\":\"string\",\"minLength\":0,\"maxLength\":0}"),
        ("integer", "1", "1.5", "{\"type\":\"integer\",\"minimum\":1,\"maximum\":1}"),
        ("number", "1", "1.5", "{\"type\":\"number\",\"minimum\":1,\"maximum\":1}"),
        ("boolean", "true", "null", "{\"type\":\"boolean\"}"),
        ("null", "null", "false", "{\"type\":\"null\"}"),
    ];
    for (ty, accepted, rejected, schema_body) in cases {
        let schema_text = format!(
            "{{\"$schema\":\"https://json-schema.org/draft/2020-12/schema\",{}}}",
            &schema_body[1..schema_body.len() - 1]
        );
        let schema =
            CompiledSchema::compile("type-boundary", schema_text.as_bytes(), &limits).unwrap();
        assert!(
            schema.validate(accepted.as_bytes(), &limits).is_ok(),
            "{ty} accept"
        );
        assert_eq!(
            schema
                .validate(rejected.as_bytes(), &limits)
                .unwrap_err()
                .class,
            ErrorClass::InvalidPayload,
            "{ty} reject"
        );
    }

    let bounds = [
        ("object", "properties", "{\"a\":null}", "{\"type\":\"object\",\"properties\":{},\"additionalProperties\":true,\"minProperties\":1,\"maxProperties\":1}"),
        ("array", "items", "[null]", "{\"type\":\"array\",\"items\":{\"type\":\"null\"},\"minItems\":1,\"maxItems\":1}"),
        ("string", "minLength", "\"é\"", "{\"type\":\"string\",\"minLength\":1,\"maxLength\":1}"),
    ];
    for (ty, _, accepted, schema_body) in bounds {
        let schema_text = format!(
            "{{\"$schema\":\"https://json-schema.org/draft/2020-12/schema\",{}}}",
            &schema_body[1..schema_body.len() - 1]
        );
        let schema =
            CompiledSchema::compile("inclusive-boundary", schema_text.as_bytes(), &limits).unwrap();
        assert!(
            schema.validate(accepted.as_bytes(), &limits).is_ok(),
            "{ty} inclusive bound"
        );
    }
}

#[test]
fn keyword_applicability_matrix() {
    let type_keywords = [
        (
            "object",
            vec![
                ("properties", serde_json::json!({"x":{"type":"null"}})),
                ("required", serde_json::json!(["x"])),
                ("additionalProperties", serde_json::json!(false)),
                ("minProperties", serde_json::json!(0)),
                ("maxProperties", serde_json::json!(1)),
            ],
        ),
        (
            "array",
            vec![
                ("items", serde_json::json!({"type":"null"})),
                ("minItems", serde_json::json!(0)),
                ("maxItems", serde_json::json!(1)),
                ("uniqueItems", serde_json::json!(true)),
            ],
        ),
        (
            "string",
            vec![
                ("minLength", serde_json::json!(0)),
                ("maxLength", serde_json::json!(1)),
            ],
        ),
        (
            "number",
            vec![
                ("minimum", serde_json::json!(0)),
                ("maximum", serde_json::json!(1)),
                ("exclusiveMinimum", serde_json::json!(0)),
                ("exclusiveMaximum", serde_json::json!(1)),
            ],
        ),
    ];
    for (applicable_type, applicable_keywords) in &type_keywords {
        for (keyword, value) in applicable_keywords {
            for other_type in [
                "object", "array", "string", "integer", "number", "boolean", "null",
            ] {
                if applicable_type == &other_type
                    || (applicable_type == &"number" && other_type == "integer")
                {
                    continue;
                }
                let mut schema = serde_json::json!({
                    "$schema":"https://json-schema.org/draft/2020-12/schema",
                    "type": other_type,
                });
                if other_type == "object" {
                    schema["additionalProperties"] = Value::Bool(false);
                }
                if other_type == "array" {
                    schema["items"] = serde_json::json!({"type":"null"});
                }
                schema[keyword] = value.clone();
                assert!(
                    CompiledSchema::compile(
                        "applicability",
                        &serde_json::to_vec(&schema).unwrap(),
                        &Limits::default()
                    )
                    .is_err(),
                    "{keyword} must not apply to {other_type}"
                );
            }
        }
    }
}

#[test]
fn deterministic_binary64_canonicalization_roundtrips() {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut checked = 0;
    while checked < 512 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let value = f64::from_bits(state);
        if !value.is_finite() {
            continue;
        }
        let number = Number::from_f64(value).unwrap();
        let json = serde_json_canonicalizer::to_string(&Value::Number(number)).unwrap();
        let reparsed: f64 = serde_json::from_str(&json).unwrap();
        if value == 0.0 {
            assert_eq!(json, "0");
            assert_eq!(reparsed, 0.0);
        } else {
            assert_eq!(reparsed.to_bits(), value.to_bits(), "{json}");
        }
        checked += 1;
    }
}

#[test]
fn deterministic_nested_json_equality_properties() {
    fn next(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    fn value(state: &mut u64, depth: usize) -> Value {
        let choice = if depth == 0 {
            next(state) % 5
        } else {
            next(state) % 7
        };
        match choice {
            0 => Value::Null,
            1 => Value::Bool(next(state) & 1 == 0),
            2 => {
                let integer = (next(state) % 2_000_001) as i64 - 1_000_000;
                Value::Number(integer.into())
            }
            3 => {
                let fraction = (next(state) % 2_000_001) as i64 - 1_000_000;
                Value::Number(Number::from_f64(fraction as f64 / 16.0).unwrap())
            }
            4 => {
                let strings = ["", "ascii", "é", "😀", "e\u{301}", "\\u0000"];
                Value::String(strings[(next(state) as usize) % strings.len()].to_owned())
            }
            5 => Value::Array(
                (0..(next(state) % 4))
                    .map(|_| value(state, depth - 1))
                    .collect(),
            ),
            _ => {
                let keys = ["a", "b", "é", "😀"];
                let count = (next(state) % 4) as usize;
                let mut object = serde_json::Map::new();
                for _ in 0..count {
                    let key = keys[(next(state) as usize) % keys.len()].to_owned();
                    object.insert(key, value(state, depth - 1));
                }
                Value::Object(object)
            }
        }
    }

    let mut state = 0xd1b5_4a32_d192_ed03;
    for index in 0..1_024 {
        let original = value(&mut state, 4);
        let peer = value(&mut state, 4);
        let canonical = serde_json_canonicalizer::to_vec(&original).unwrap();
        let reparsed: Value = serde_json::from_slice(&canonical).unwrap();
        let peer_canonical = serde_json_canonicalizer::to_vec(&peer).unwrap();
        let mut pair_work = u64::MAX;
        assert_eq!(
            json_equal_budgeted(&original, &peer, &mut pair_work, None).unwrap(),
            canonical == peer_canonical,
            "equality agrees with JCS value identity {index}"
        );
        let mut forward_work = u64::MAX;
        let mut reverse_work = u64::MAX;
        let mut reflexive_work = u64::MAX;
        assert!(
            json_equal_budgeted(&original, &reparsed, &mut forward_work, None).unwrap(),
            "roundtrip {index}"
        );
        assert!(
            json_equal_budgeted(&reparsed, &original, &mut reverse_work, None).unwrap(),
            "symmetric {index}"
        );
        assert!(
            json_equal_budgeted(&original, &original, &mut reflexive_work, None).unwrap(),
            "reflexive {index}"
        );
        assert_eq!(
            serde_json_canonicalizer::to_vec(&reparsed).unwrap(),
            canonical,
            "canonical stability {index}"
        );
    }
}

#[test]
fn depth_and_nested_reference_boundaries() {
    assert!(parse_json(b"[]", 1024, 1).is_ok());
    assert_eq!(
        parse_json(b"[[]]", 1024, 1).unwrap_err().code,
        "depth_limit"
    );
    assert!(parse_json(b"[[[]]]", 1024, 3).is_ok());
    assert_eq!(
        parse_json(b"[[[[]]]]", 1024, 3).unwrap_err().code,
        "depth_limit"
    );

    let schema = br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"outer":{"$ref":"#/$defs/outer"}},"additionalProperties":false,"$defs":{"outer":{"type":"object","properties":{"inner":{"$ref":"#/$defs/leaf"}},"additionalProperties":false},"leaf":{"type":"string","minLength":2}}}"##;
    let compiled = CompiledSchema::compile("nested-ref-graph", schema, &Limits::default()).unwrap();
    assert!(compiled
        .validate(br#"{"outer":{"inner":"ok"}}"#, &Limits::default())
        .is_ok());
    assert_eq!(
        compiled
            .validate(br#"{"outer":{"inner":"x"}}"#, &Limits::default())
            .unwrap_err()
            .class,
        ErrorClass::InvalidPayload
    );

    let minimum_depth = (0..=16)
        .find(|depth| {
            let limits = Limits {
                schema_depth: *depth,
                ..Limits::default()
            };
            CompiledSchema::compile("depth-probe", schema, &limits).is_ok()
        })
        .expect("schema graph fits within the probe range");
    let exact = Limits {
        schema_depth: minimum_depth,
        ..Limits::default()
    };
    assert!(CompiledSchema::compile("depth-exact", schema, &exact).is_ok());
    let below_exact = Limits {
        schema_depth: minimum_depth - 1,
        ..Limits::default()
    };
    assert_eq!(
        CompiledSchema::compile("depth-below-exact", schema, &below_exact)
            .unwrap_err()
            .class,
        ErrorClass::ResourceExhausted
    );

    let refs_in_keyword_children = [
        (
            br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"array","items":{"$ref":"#/$defs/leaf"},"$defs":{"leaf":{"type":"null"}}}"##.as_slice(),
            b"[null]".as_slice(),
        ),
        (
            br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","additionalProperties":{"$ref":"#/$defs/leaf"},"$defs":{"leaf":{"type":"null"}}}"##.as_slice(),
            br#"{"extra":null}"#.as_slice(),
        ),
        (
            br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"null","$defs":{"holder":{"type":"object","properties":{"v":{"$ref":"#/$defs/leaf"}},"additionalProperties":false},"leaf":{"type":"null"}}}"##.as_slice(),
            b"null".as_slice(),
        ),
    ];
    for (schema, payload) in refs_in_keyword_children {
        let compiled =
            CompiledSchema::compile("keyword-child-ref", schema, &Limits::default()).unwrap();
        assert!(compiled.validate(payload, &Limits::default()).is_ok());
    }
}

#[test]
fn deadline_checkpoints_cover_internal_scans() {
    let expired = Instant::now() - Duration::from_secs(1);
    let input = format!("[\"{}\"]", "x".repeat(16_384));
    let mut work = u64::MAX;
    assert_eq!(
        parse_json_inner(
            input.as_bytes(),
            input.len(),
            8,
            Some(&mut work),
            Some(expired)
        )
        .unwrap_err()
        .code,
        "validation_deadline"
    );

    let limits = Limits {
        deadline: std::time::Duration::ZERO,
        ..Limits::default()
    };
    assert_eq!(
        CompiledSchema::compile(
            "deadline",
            br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"null"}"#,
            &limits,
        )
        .unwrap_err()
        .code,
        "validation_deadline"
    );
    let schema = CompiledSchema::compile(
        "deadline",
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"null"}"#,
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(
        schema.validate(b"null", &limits).unwrap_err().code,
        "validation_deadline"
    );
    let mut work = u64::MAX;
    assert_eq!(
        validate_node(
            &schema.root,
            &schema.references,
            &Value::Null,
            "",
            &mut work,
            Some(expired),
        )
        .unwrap_err()
        .code,
        "validation_deadline"
    );
    assert_eq!(
        json_equal_budgeted(&Value::Null, &Value::Null, &mut work, Some(expired))
            .unwrap_err()
            .code,
        "validation_deadline"
    );
}

#[test]
fn end_to_end_compile_work_boundaries() {
    let schemas: [(&str, &[u8]); 6] = [
        (
            "typed-object",
            br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"x":{"type":"integer","minimum":0}},"required":["x"],"additionalProperties":false}"#,
        ),
        (
            "nested-array",
            br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"array","items":{"type":"string","minLength":1},"minItems":1,"uniqueItems":true}"#,
        ),
        (
            "enum-const",
            br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"number","enum":[1,2.5,3e2],"const":1}"#,
        ),
        (
            "ref-defs",
            br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"v":{"$ref":"#/$defs/value"}},"additionalProperties":false,"$defs":{"value":{"type":"array","items":{"type":"integer"}}}}"##,
        ),
        (
            "unreferenced-definition",
            br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"null","$defs":{"unused":{"type":"string","maxLength":3}}}"#,
        ),
        (
            "pointer-escape",
            br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"v":{"$ref":"#/$defs/a~1b~0c"}},"additionalProperties":false,"$defs":{"a/b~c":{"type":"boolean"}}}"##,
        ),
    ];
    for (id, schema_bytes) in schemas {
        let sufficient = Limits {
            validation_work: 100_000,
            deadline: Duration::from_secs(5),
            ..Limits::default()
        };
        assert!(
            CompiledSchema::compile(id, schema_bytes, &sufficient).is_ok(),
            "{id} baseline"
        );
        let mut low = 1u64;
        let mut high = sufficient.validation_work;
        while low < high {
            let mid = low + (high - low) / 2;
            let limits = Limits {
                validation_work: mid,
                deadline: Duration::from_secs(5),
                ..Limits::default()
            };
            if CompiledSchema::compile(id, schema_bytes, &limits).is_ok() {
                high = mid;
            } else {
                low = mid + 1;
            }
        }
        let exact = Limits {
            validation_work: low,
            deadline: Duration::from_secs(5),
            ..Limits::default()
        };
        assert!(
            CompiledSchema::compile(id, schema_bytes, &exact).is_ok(),
            "{id} exact work={low}"
        );
        let short = Limits {
            validation_work: low - 1,
            deadline: Duration::from_secs(5),
            ..Limits::default()
        };
        assert_eq!(
            CompiledSchema::compile(id, schema_bytes, &short)
                .unwrap_err()
                .class,
            ErrorClass::ResourceExhausted,
            "{id} one unit short"
        );
    }
}

#[test]
fn end_to_end_validation_work_boundaries() {
    let cases: [(&str, &[u8], &[u8]); 8] = [
        (
            "enum-const",
            br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"string","const":"ok","enum":["ok","yes"]}"#,
            br#""ok""#,
        ),
        (
            "object-required-properties",
            br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"a":{"type":"integer","minimum":0}},"required":["a"],"additionalProperties":false,"minProperties":1,"maxProperties":1}"#,
            br#"{"a":1}"#,
        ),
        (
            "array-items-unique",
            br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"array","items":{"type":"null"},"minItems":1,"maxItems":2,"uniqueItems":true}"#,
            br#"[null]"#,
        ),
        (
            "string-unicode-bounds",
            br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"string","minLength":1,"maxLength":2}"#,
            "\"é😀\"".as_bytes(),
        ),
        (
            "number-exclusive-bounds",
            br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"number","exclusiveMinimum":0,"maximum":2}"#,
            b"1",
        ),
        (
            "nested-reference",
            br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"v":{"$ref":"#/$defs/item"}},"additionalProperties":false,"$defs":{"item":{"type":"array","items":{"type":"integer"},"minItems":1}}}"##,
            br#"{"v":[1,2]}"#,
        ),
        (
            "additional-schema",
            br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{},"additionalProperties":{"type":"boolean"}}"#,
            br#"{"x":true}"#,
        ),
        (
            "nested-equality",
            br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"array","items":{"type":"object","properties":{"x":{"type":"array","items":{"type":"number"}}},"additionalProperties":false},"uniqueItems":true}"#,
            br#"[{"x":[1,2]},{"x":[3]}]"#,
        ),
    ];
    for (id, schema_bytes, payload) in cases {
        let sufficient = 100_000;
        let baseline = Limits {
            validation_work: sufficient,
            deadline: Duration::from_secs(5),
            ..Limits::default()
        };
        let schema = CompiledSchema::compile(id, schema_bytes, &baseline).unwrap();
        assert!(schema.validate(payload, &baseline).is_ok(), "{id} baseline");
        let mut low = 1u64;
        let mut high = sufficient;
        while low < high {
            let mid = low + (high - low) / 2;
            let limits = Limits {
                validation_work: mid,
                deadline: Duration::from_secs(5),
                ..Limits::default()
            };
            if schema.validate(payload, &limits).is_ok() {
                high = mid;
            } else {
                low = mid + 1;
            }
        }
        let exact = Limits {
            validation_work: low,
            deadline: Duration::from_secs(5),
            ..Limits::default()
        };
        assert!(
            schema.validate(payload, &exact).is_ok(),
            "{id} exact work={low}"
        );
        let short = Limits {
            validation_work: low - 1,
            deadline: Duration::from_secs(5),
            ..Limits::default()
        };
        assert_eq!(
            schema.validate(payload, &short).unwrap_err().class,
            ErrorClass::ResourceExhausted,
            "{id} one unit short"
        );
    }
}

#[test]
fn byte_limit_exact_boundaries() {
    let schema = br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"null"}"#;
    let payload = b"null";
    let exact = Limits {
        schema_bytes: schema.len(),
        payload_bytes: payload.len(),
        ..Limits::default()
    };
    let compiled = CompiledSchema::compile("bytes-exact", schema, &exact).unwrap();
    assert!(compiled.validate(payload, &exact).is_ok());

    let schema_too_small = Limits {
        schema_bytes: schema.len() - 1,
        ..exact.clone()
    };
    assert_eq!(
        CompiledSchema::compile("bytes-under", schema, &schema_too_small)
            .unwrap_err()
            .class,
        ErrorClass::ResourceExhausted
    );
    let payload_too_small = Limits {
        payload_bytes: payload.len() - 1,
        ..exact
    };
    let compiled = CompiledSchema::compile("payload-bytes", schema, &Limits::default()).unwrap();
    assert_eq!(
        compiled
            .validate(payload, &payload_too_small)
            .unwrap_err()
            .class,
        ErrorClass::ResourceExhausted
    );
    assert_eq!(
        parse_json(b"x", 0, 0).unwrap_err().class,
        ErrorClass::ResourceExhausted,
        "byte limit is enforced before attempting syntax parsing"
    );
}

#[test]
fn deterministic_work_budget_boundaries() {
    let payload = br#"{"a":[1]}"#;
    let parsed = parse_json(payload, 128, 8).unwrap();
    let mut exact_parse_work = 6;
    charge_value(&parsed, &mut exact_parse_work).unwrap();
    assert_eq!(exact_parse_work, 0);
    let mut short_parse_work = 5;
    assert_eq!(
        charge_value(&parsed, &mut short_parse_work)
            .unwrap_err()
            .class,
        ErrorClass::ResourceExhausted
    );

    let schema = br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"null"}"#;
    let mut limits = Limits::default();
    let mut compile_work = 10_000;
    let doc = parse_json_with_budget(schema, schema.len(), 8, &mut compile_work).unwrap();
    canonicalize_charged(
        &doc,
        &mut compile_work,
        Instant::now() + Duration::from_secs(10),
    )
    .unwrap();
    let mut node_count = 0;
    compile_node(
        &doc,
        &doc,
        "",
        &limits,
        &mut node_count,
        &mut compile_work,
        None,
    )
    .unwrap();
    collect_schema_node_addresses(
        &doc,
        &mut HashSet::new(),
        &mut compile_work,
        Instant::now() + Duration::from_secs(10),
    )
    .unwrap();
    compile_references(
        &doc,
        &doc,
        "",
        &limits,
        &mut compile_work,
        &mut node_count,
        &mut HashSet::new(),
        &mut BTreeMap::new(),
        &mut HashSet::new(),
        0,
        Instant::now() + Duration::from_secs(10),
    )
    .unwrap();
    detect_cycles(
        &doc,
        &mut compile_work,
        Instant::now() + Duration::from_secs(10),
    )
    .unwrap();
    let exact = 10_000 - compile_work;
    limits.validation_work = exact;
    assert!(CompiledSchema::compile("budget", schema, &limits).is_ok());
    limits.validation_work = exact - 1;
    assert_eq!(
        CompiledSchema::compile("budget", schema, &limits)
            .unwrap_err()
            .class,
        ErrorClass::ResourceExhausted
    );

    let mut equality_work = 11;
    assert!(json_equal_budgeted(
        &serde_json::json!({"é": [1]}),
        &serde_json::json!({"é": [1.0]}),
        &mut equality_work,
        None,
    )
    .unwrap());
    assert_eq!(equality_work, 0);
    let mut insufficient = 10;
    assert_eq!(
        json_equal_budgeted(
            &serde_json::json!({"é": [1]}),
            &serde_json::json!({"é": [1.0]}),
            &mut insufficient,
            None,
        )
        .unwrap_err()
        .class,
        ErrorClass::ResourceExhausted
    );

    let unique = CompiledSchema::compile(
        "unique-budget",
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"array","items":{"type":"null"},"uniqueItems":true}"#,
        &Limits::default(),
    )
    .unwrap();
    let payload = b"[null,null]";
    let mut work = 10_000;
    let value = parse_json_with_budget(payload, payload.len(), 8, &mut work).unwrap();
    let mut validation_work = 10_000;
    validate_node(
        &unique.root,
        &unique.references,
        &value,
        "",
        &mut validation_work,
        None,
    )
    .unwrap_err();
    let used = 10_000 - validation_work;
    let budget = used - 1;
    let budgeted = Limits {
        validation_work: payload.len() as u64 + 5 + budget,
        ..Limits::default()
    };
    let result = unique.validate(payload, &budgeted);
    assert_eq!(
        result.unwrap_err().class,
        ErrorClass::ResourceExhausted,
        "pair comparison must be charged before returning duplicate"
    );
}

#[test]
fn jcs_rfc8785_number_and_key_order_vectors() {
    let value: Value = serde_json::from_str(
        r#"{"numbers":[333333333.33333329,1E30,4.50,2e-3,0.000000000000000000000000001],"z":"\u20ac","a":"\n"}"#,
    )
    .unwrap();
    let canonical = serde_json_canonicalizer::to_string(&value).unwrap();
    assert_eq!(
        canonical,
        r#"{"a":"\n","numbers":[333333333.3333333,1e+30,4.5,0.002,1e-27],"z":"€"}"#
    );
    let negative_zero = parse_json(b"-0", 32, 2).unwrap();
    let positive_zero = parse_json(b"0", 32, 2).unwrap();
    assert_eq!(
        serde_json_canonicalizer::to_string(&negative_zero).unwrap(),
        serde_json_canonicalizer::to_string(&positive_zero).unwrap()
    );

    let parsed = parse_json(
        br#"{"numbers":[333333333.33333329,4.50,2e-3,0.000000000000000000000000001],"z":"\u20ac","a":"\n"}"#,
        512,
        8,
    )
    .unwrap();
    let schema = CompiledSchema::compile(
        "jcs",
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"null"}"#,
        &Limits::default(),
    )
    .unwrap();
    let mut budget = u64::MAX;
    let canonical = canonicalize_charged(
        &parsed,
        &mut budget,
        Instant::now() + Duration::from_secs(10),
    )
    .unwrap();
    assert_eq!(
        Sha256::digest(canonical),
        Sha256::digest(serde_json_canonicalizer::to_vec(&parsed).unwrap())
    );
    assert_ne!(schema.digest, [0; 32]);
    let schema_value: Value = serde_json::from_slice(
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"null"}"#,
    )
    .unwrap();
    let expected_digest: [u8; 32] =
        Sha256::digest(serde_json_canonicalizer::to_vec(&schema_value).unwrap()).into();
    assert_eq!(schema.digest, expected_digest);

    let utf16_order: Value = serde_json::from_str(r#"{"\uE000":1,"\uD800\uDC00":2}"#).unwrap();
    assert_eq!(
        serde_json_canonicalizer::to_string(&utf16_order).unwrap(),
        r#"{"𐀀":2,"":1}"#
    );
    let escaping: Value =
        serde_json::from_str(r#"{"slash":"/","control":"\u000f","quote":"\\\""}"#).unwrap();
    assert_eq!(
        serde_json_canonicalizer::to_string(&escaping).unwrap(),
        r#"{"control":"\u000f","quote":"\\\"","slash":"/"}"#
    );

    let rfc_values: Value = serde_json::from_str(
        r#"{"numbers":[333333333.33333329,1E30,4.50,2e-3,0.000000000000000000000000001],"string":"\u20ac$\u000F\u000aA'\u0042\u0022\u005c\\\"\/","literals":[null,true,false]}"#,
    )
    .unwrap();
    assert_eq!(
        serde_json_canonicalizer::to_string(&rfc_values).unwrap(),
        r#"{"literals":[null,true,false],"numbers":[333333333.3333333,1e+30,4.5,0.002,1e-27],"string":"€$\u000f\nA'B\"\\\\\"/"}"#
    );

    let nested: Value = serde_json::from_str(
        r#"{"1":{"f":{"f":"hi","F":5},"\n":56.0},"10":{},"":"empty","a":{},"111":[{"e":"yes","E":"no"}],"A":{}}"#,
    )
    .unwrap();
    assert_eq!(
        serde_json_canonicalizer::to_string(&nested).unwrap(),
        r#"{"":"empty","1":{"\n":56,"f":{"F":5,"f":"hi"}},"10":{},"111":[{"E":"no","e":"yes"}],"A":{},"a":{}}"#
    );

    let weird: Value = serde_json::from_str(
        r#"{"\u20ac":"Euro Sign","\r":"Carriage Return","\u000a":"Newline","1":"One","\u0080":"Control\u007f","\ud83d\ude02":"Smiley","\u00f6":"Latin Small Letter O With Diaeresis","\ufb33":"Hebrew Letter Dalet With Dagesh","</script>":"Browser Challenge"}"#,
    )
    .unwrap();
    let weird_canonical = serde_json_canonicalizer::to_string(&weird)
        .unwrap()
        .replace('\u{7f}', "<DEL>");
    assert_eq!(
        weird_canonical,
        r#"{"\n":"Newline","\r":"Carriage Return","1":"One","</script>":"Browser Challenge","":"Control<DEL>","ö":"Latin Small Letter O With Diaeresis","€":"Euro Sign","😂":"Smiley","דּ":"Hebrew Letter Dalet With Dagesh"}"#
    );

    let unicode: Value = serde_json::from_str(r#"{"Unnormalized Unicode":"A\u030a"}"#).unwrap();
    assert_eq!(
        serde_json_canonicalizer::to_string(&unicode).unwrap(),
        format!("{{\"Unnormalized Unicode\":\"A{}\"}}", '\u{030a}')
    );
}

#[test]
fn independent_project_jcs_vectors() {
    let vectors: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("../fixtures/jcs-project-vectors.json")).unwrap();
    assert_eq!(vectors.len(), 6);
    let expected_digests = [
        "099601b171cafed97c333f8878d68e7f8c8f795412adb34b2fdcf0e7c7beac42",
        "d99d0ebdcb0033cb858cfa830ae46bc0fb3309413b271f1da828c89901a27ed5",
        "605f65004ec2db7692522a0852c22f1c989e036d547e88963d1a3143cf3195d5",
        "0d99aad92a125196ff887876643fd3206786a84ddce2cee52ba4ad256d2381d3",
        "2d5e01a318d0f0879ab568c4be289c8b1f64ef8921a53c6277d5e069978baacb",
        "6af595a9aa80110b964b4de3f82a05fa6ae7423005019bacfa2620dddc4e94d1",
    ];
    for (vector, expected_digest) in vectors.into_iter().zip(expected_digests) {
        let id = vector["id"].as_str().unwrap();
        let input = vector["input"].as_str().unwrap();
        let expected = vector["canonical"].as_str().unwrap();
        let value: Value = serde_json::from_str(input).unwrap();
        let canonical = serde_json_canonicalizer::to_string(&value).unwrap();
        assert_eq!(canonical, expected, "{id}");
        let digest = Sha256::digest(canonical.as_bytes());
        assert_eq!(digest.as_slice(), hex_to_bytes(expected_digest), "{id}");
    }
}

#[test]
#[ignore = "set ROUTER_JSON_SCHEMA_ES6_CORPUS to the generated ES6 number corpus"]
fn official_es6_number_corpus() {
    use std::io::{BufRead, BufReader};

    let path = std::env::var("ROUTER_JSON_SCHEMA_ES6_CORPUS")
        .expect("set ROUTER_JSON_SCHEMA_ES6_CORPUS to the generated corpus path");
    let file = std::fs::File::open(path).unwrap();
    let mut count = 0usize;
    for (line_number, line) in BufReader::new(file).lines().enumerate() {
        let line = line.unwrap();
        let (bits, expected) = line
            .split_once(',')
            .unwrap_or_else(|| panic!("invalid corpus line {}", line_number + 1));
        let value = f64::from_bits(
            u64::from_str_radix(bits, 16)
                .unwrap_or_else(|_| panic!("invalid IEEE-754 bits on line {}", line_number + 1)),
        );
        assert!(
            value.is_finite(),
            "non-finite value on line {}",
            line_number + 1
        );
        let number = Number::from_f64(value).unwrap();
        let canonical = serde_json_canonicalizer::to_string(&Value::Number(number)).unwrap();
        assert_eq!(canonical, expected, "ES6 corpus line {}", line_number + 1);
        count += 1;
    }
    assert!(count > 0, "ES6 number corpus was empty");
    eprintln!("verified {count} ES6 number serialization vectors");
}

fn hex_to_bytes(hex: &str) -> Vec<u8> {
    hex.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let digit = |byte: u8| match byte {
                b'0'..=b'9' => byte - b'0',
                b'a'..=b'f' => byte - b'a' + 10,
                _ => panic!("invalid hex digit"),
            };
            digit(pair[0]) * 16 + digit(pair[1])
        })
        .collect()
}

#[test]
fn references_and_canonical_digest() {
    let limits = Limits::default();
    let a = CompiledSchema::compile(
        "x",
        br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"v":{"$ref":"#/$defs/v"}},"additionalProperties":false,"$defs":{"v":{"type":"string"}}}"##,
        &limits,
    )
    .unwrap();
    assert!(a.validate(br#"{"v":"ok"}"#, &limits).is_ok());
    let nested = CompiledSchema::compile("nested", br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"outer":{"type":"object","properties":{"inner":{"$ref":"#/$defs/text"}},"additionalProperties":false}},"additionalProperties":false,"$defs":{"text":{"type":"string"}}}"##, &limits).unwrap();
    assert!(nested
        .validate(br#"{"outer":{"inner":"ok"}}"#, &limits)
        .is_ok());
    let nested_defs = CompiledSchema::compile(
        "nested-defs",
        br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"v":{"type":"null"}},"additionalProperties":false,"$defs":{"unused":{"$ref":"#/$defs/text"},"text":{"type":"string"}}}"##,
        &limits,
    );
    assert!(nested_defs.is_ok());
    let object_unique = CompiledSchema::compile("unique", br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"array","items":{"type":"object","properties":{"a":{"type":"integer"}},"additionalProperties":false},"uniqueItems":true}"#, &limits).unwrap();
    assert!(object_unique
        .validate(br#"[{"a":1,"b":2},{"a":1}]"#, &limits)
        .is_err());
    let cycle = CompiledSchema::compile(
        "cycle",
        br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"null","$defs":{"a":{"$ref":"#/$defs/b"},"b":{"$ref":"#/$defs/a"}}}"##,
        &limits,
    );
    assert_eq!(cycle.unwrap_err().code, "reference_cycle");
    let invalid_unreferenced = CompiledSchema::compile(
        "defs",
        br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"string","$defs":{"unused":{"type":"object","additionalProperties":false,"pattern":"x"}}}"##,
        &limits,
    );
    assert_eq!(invalid_unreferenced.unwrap_err().code, "unknown_keyword");
    let nested_ref_target_invalid = CompiledSchema::compile(
        "invalid-ref-target",
        br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"v":{"$ref":"#/$defs/text"}},"additionalProperties":false,"$defs":{"text":{"type":"string","pattern":"x"}}}"##,
        &limits,
    );
    assert_eq!(
        nested_ref_target_invalid.unwrap_err().code,
        "unknown_keyword"
    );
    let bad_escape = CompiledSchema::compile(
        "bad",
        br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"bad":{"$ref":"#/$defs/x~2y"}},"additionalProperties":false}"##,
        &limits,
    );
    assert_eq!(bad_escape.unwrap_err().code, "unresolved_ref");
    let ref_annotations = CompiledSchema::compile(
        "ref-annotations",
        br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"v":{"$ref":"#/$defs/text","title":"annotation","description":"annotation"}},"additionalProperties":false,"$defs":{"text":{"type":"string"}}}"##,
        &limits,
    )
    .unwrap();
    assert!(ref_annotations.validate(br#"{"v":"ok"}"#, &limits).is_ok());
    let escaped_tilde = CompiledSchema::compile(
        "escaped-tilde",
        br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"v":{"$ref":"#/$defs/a~0b"}},"additionalProperties":false,"$defs":{"a~b":{"type":"null"}}}"##,
        &limits,
    )
    .unwrap();
    assert!(escaped_tilde.validate(br#"{"v":null}"#, &limits).is_ok());
    let percent_encoded_pointer = CompiledSchema::compile(
        "percent-encoded-pointer",
        br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"v":{"$ref":"#/%24defs/a%20b"}},"additionalProperties":false,"$defs":{"a b":{"type":"null"}}}"##,
        &limits,
    )
    .unwrap();
    assert!(percent_encoded_pointer
        .validate(br#"{"v":null}"#, &limits)
        .is_ok());
    for malformed in [
        br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"v":{"$ref":"#/%2"}},"additionalProperties":false}"##.as_slice(),
        br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"v":{"$ref":"#/%GG"}},"additionalProperties":false}"##.as_slice(),
    ] {
        assert_eq!(
            CompiledSchema::compile("malformed-percent-ref", malformed, &limits)
                .unwrap_err()
                .code,
            "unresolved_ref"
        );
    }
    let nested_ref_cycle = CompiledSchema::compile(
        "nested-cycle",
        br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"v":{"$ref":"#/$defs/a"}},"additionalProperties":false,"$defs":{"a":{"$ref":"#/$defs/b"},"b":{"$ref":"#/$defs/a"}}}"##,
        &limits,
    );
    assert_eq!(nested_ref_cycle.unwrap_err().code, "reference_cycle");
    let non_schema_target = CompiledSchema::compile(
        "non-schema-target",
        br##"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"v":{"$ref":"#/title"}},"additionalProperties":false,"title":"not a schema"}"##,
        &limits,
    );
    assert_eq!(non_schema_target.unwrap_err().code, "ref_target_not_schema");
    let b = CompiledSchema::compile(
        "x",
        br#"{ "$schema":"https://json-schema.org/draft/2020-12/schema", "type" : "string" }"#,
        &limits,
    )
    .unwrap();
    let c = CompiledSchema::compile(
        "x",
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"string"}"#,
        &limits,
    )
    .unwrap();
    assert_eq!(b.digest, c.digest);
    let jcs_numbers = CompiledSchema::compile(
        "jcs-numbers",
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"number","const":333333333.33333329}"#,
        &limits,
    )
    .unwrap();
    assert!(jcs_numbers.validate(b"333333333.3333333", &limits).is_ok());
    let key_order_a = CompiledSchema::compile("ordered", br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"b":{"type":"null"},"a":{"type":"null"}},"additionalProperties":false}"#, &limits).unwrap();
    let key_order_b = CompiledSchema::compile("ordered", br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","additionalProperties":false,"properties":{"a":{"type":"null"},"b":{"type":"null"}},"type":"object"}"#, &limits).unwrap();
    assert_eq!(key_order_a.digest, key_order_b.digest);
    let object_number_schema = CompiledSchema::compile("number-eq", br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"v":{"type":"number","const":1}},"additionalProperties":false}"#, &limits).unwrap();
    assert!(object_number_schema
        .validate(br#"{"v":1.0}"#, &limits)
        .is_ok());
}
