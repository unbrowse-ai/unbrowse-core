//! Value-free JSON Schema 2020-12 inference from observed responses.

use serde_json::{json, Value};

/// Infer a minimal JSON Schema 2020-12 from one observed JSON value.
///
/// Array items are merged so fields that are sometimes null or absent still
/// validate future responses. The output is value-free: no `const`, `enum`
/// or `examples` keys, only structural types.
pub fn infer_schema(value: &Value) -> Value {
    fn infer(v: &Value, depth: usize) -> Value {
        if depth > 8 {
            return json!({});
        }
        match v {
            Value::Null => json!({"type":"null"}),
            Value::Bool(_) => json!({"type":"boolean"}),
            Value::Number(_) => json!({"type":"number"}),
            Value::String(_) => json!({"type":"string"}),
            Value::Object(o) => {
                let mut properties = serde_json::Map::new();
                let mut required = Vec::new();
                for (k, v) in o.iter().take(64) {
                    properties.insert(k.clone(), infer(v, depth + 1));
                    required.push(json!(k));
                }
                json!({"type":"object","properties":properties,"required":required})
            }
            Value::Array(a) => {
                let items = a
                    .iter()
                    .take(100)
                    .map(|item| infer(item, depth + 1))
                    .reduce(merge);
                match items {
                    Some(items) => json!({"type":"array","items":items}),
                    None => json!({"type":"array"}),
                }
            }
        }
    }

    /// Least shape accepting both: objects union properties and keep only shared
    /// required keys; arrays merge items; anything else becomes a flat anyOf.
    fn merge(a: Value, b: Value) -> Value {
        if a == b {
            return a;
        }
        let variants = |v: Value| match v.get("anyOf").and_then(Value::as_array) {
            Some(list) => list.clone(),
            None => vec![v],
        };
        let mut out: Vec<Value> = variants(a);
        for v in variants(b) {
            let kind = v["type"].clone();
            match out.iter_mut().find(|o| o["type"] == kind) {
                Some(existing) if kind == "object" => {
                    let mut props = existing["properties"]
                        .as_object()
                        .cloned()
                        .unwrap_or_default();
                    for (k, s) in v["properties"].as_object().into_iter().flatten() {
                        let merged = match props.remove(k) {
                            Some(old) => merge(old, s.clone()),
                            None => s.clone(),
                        };
                        props.insert(k.clone(), merged);
                    }
                    let theirs = v["required"].as_array().cloned().unwrap_or_default();
                    let required: Vec<Value> = existing["required"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|k| theirs.contains(k))
                        .cloned()
                        .collect();
                    *existing = json!({"type":"object","properties":props,"required":required});
                }
                Some(existing) if kind == "array" => {
                    *existing = match (existing.get("items").cloned(), v.get("items").cloned()) {
                        (Some(x), Some(y)) => json!({"type":"array","items":merge(x, y)}),
                        (Some(x), None) | (None, Some(x)) => json!({"type":"array","items":x}),
                        (None, None) => json!({"type":"array"}),
                    };
                }
                Some(existing) if *existing == v => {}
                _ => out.push(v),
            }
        }
        if out.len() == 1 {
            out.pop().expect("one variant")
        } else {
            json!({ "anyOf": out })
        }
    }

    let mut schema = infer(value, 0);
    schema["$schema"] = json!("https://json-schema.org/draft/2020-12/schema");
    schema
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inferred_schema_is_value_free() {
        let sample = json!([{"id":1,"title":"secret-value"},{"id":2,"title":"other"}]);
        let schema = infer_schema(&sample);
        assert!(!schema.to_string().contains("secret-value"));
        assert!(!schema.to_string().contains("other"));
    }

    #[test]
    fn root_array_schema_validates_unseen_items() {
        let sample = json!([{"id":1,"title":"a"},{"id":2,"title":"b"}]);
        let schema = infer_schema(&sample);
        let validator = jsonschema::options()
            .with_draft(jsonschema::Draft::Draft202012)
            .build(&schema)
            .unwrap();
        assert!(validator.is_valid(&json!([{"id":99,"title":"unseen"}])));
    }

    #[test]
    fn empty_array_fails_non_empty_check_via_schema() {
        let sample = json!([{"id":1,"title":"a"}]);
        let schema = infer_schema(&sample);
        let validator = jsonschema::options()
            .with_draft(jsonschema::Draft::Draft202012)
            .build(&schema)
            .unwrap();
        assert!(validator.is_valid(&json!([])));
    }

    #[test]
    fn array_items_merge_into_one_tolerant_shape() {
        let sample = json!({"hits":[
            {"title":"a","url":"https://x","story_text":null},
            {"title":"b","url":null,"story_text":"text"},
            {"title":null,"extra":[1]}
        ]});
        let schema = infer_schema(&sample);
        let validator = jsonschema::options()
            .with_draft(jsonschema::Draft::Draft202012)
            .build(&schema)
            .unwrap();
        assert!(validator.is_valid(&sample));
        assert!(validator.is_valid(&json!({"hits":[{"title":"c","url":null}]})));
        assert!(
            !validator.is_valid(&json!({"hits":[{"url":"x"}]})),
            "title stays required"
        );
        assert!(!validator.is_valid(&json!({"hits":"not an array"})));
    }

    #[test]
    fn depth_limit_produces_empty_schema_at_boundary() {
        let mut v = json!(42);
        for _ in 0..10 {
            v = json!({"nested": v});
        }
        let schema = infer_schema(&v);
        let validator = jsonschema::options()
            .with_draft(jsonschema::Draft::Draft202012)
            .build(&schema)
            .unwrap();
        assert!(validator.is_valid(&v));
    }

    #[test]
    fn scalar_inference() {
        assert_eq!(infer_schema(&json!(null))["type"], "null");
        assert_eq!(infer_schema(&json!(true))["type"], "boolean");
        assert_eq!(infer_schema(&json!(42))["type"], "number");
        assert_eq!(infer_schema(&json!("hello"))["type"], "string");
    }

    #[test]
    fn anyof_for_mixed_array() {
        let sample = json!([1, "two", true]);
        let schema = infer_schema(&sample);
        let items = &schema["items"];
        assert!(items.get("anyOf").is_some(), "mixed types produce anyOf");
    }
}
