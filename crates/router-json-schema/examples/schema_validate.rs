use router_json_schema::{CompiledSchema, Limits};
use std::hint::black_box;
use std::time::Instant;

const SCHEMA: &[u8] = br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"id":{"type":"integer","minimum":0},"name":{"type":"string","minLength":1},"active":{"type":"boolean"}},"required":["id","name","active"],"additionalProperties":false}"#;
const PAYLOAD: &[u8] = br#"{"id":42,"name":"router-benchmark","active":true}"#;
const WARMUP: u64 = 1000;
const ITERATIONS: u64 = 100_000;

fn main() {
    let limits = Limits::default();
    let schema = CompiledSchema::compile("bench", SCHEMA, &limits).expect("compile schema");
    for _ in 0..WARMUP {
        black_box(
            schema
                .validate(black_box(PAYLOAD), &limits)
                .expect("valid payload"),
        );
    }
    let start = Instant::now();
    for _ in 0..ITERATIONS {
        black_box(
            schema
                .validate(black_box(PAYLOAD), &limits)
                .expect("valid payload"),
        );
    }
    let elapsed = start.elapsed();
    println!("workload=schema_validate iterations={ITERATIONS} warmup={WARMUP} payload_bytes={} elapsed_ns={} ns_per_op={:.2} ops_per_sec={:.2}", PAYLOAD.len(), elapsed.as_nanos(), elapsed.as_nanos() as f64 / ITERATIONS as f64, ITERATIONS as f64 / elapsed.as_secs_f64());
}
