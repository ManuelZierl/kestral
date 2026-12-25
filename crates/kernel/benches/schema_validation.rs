use serde_json::json;
use std::{hint::black_box, time::Instant};

fn main() {
    let schema = json!({
        "type":"object", "required":["text"], "additionalProperties":false,
        "properties":{"text":{"type":"string","maxLength":4096}}
    });
    let input = json!({"text":"test"});
    let compiled = jsonschema::validator_for(&schema).unwrap();
    for reuse in [false, true] {
        let start = Instant::now();
        for _ in 0..10_000 {
            let fresh;
            let validator = if reuse {
                &compiled
            } else {
                fresh = jsonschema::validator_for(black_box(&schema)).unwrap();
                &fresh
            };
            assert!(validator.iter_errors(black_box(&input)).next().is_none());
        }
        println!("reuse={reuse}: {:?} for 10000 validations", start.elapsed());
    }
}
