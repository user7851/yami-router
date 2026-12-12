#![no_main]

use libfuzzer_sys::fuzz_target;
use router_json_schema::{CompiledSchema, Limits};

fuzz_target!(|data: &[u8]| {
    let Some(separator) = data.iter().position(|byte| *byte == 0) else {
        return;
    };
    let (schema_bytes, payload_with_separator) = data.split_at(separator);
    let payload_bytes = &payload_with_separator[1..];
    let limits = Limits {
        schema_bytes: 64 * 1024,
        payload_bytes: 64 * 1024,
        schema_depth: 64,
        payload_depth: 64,
        schema_nodes: 10_000,
        validation_work: 100_000,
        deadline: std::time::Duration::from_secs(2),
    };
    let Ok(schema) = CompiledSchema::compile("fuzz", schema_bytes, &limits) else {
        return;
    };
    let _ = schema.validate(payload_bytes, &limits);
});
