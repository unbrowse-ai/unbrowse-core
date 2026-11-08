use super::*;

fn types_with(name: &str, schema: Value) -> Map<String, Value> {
    let mut t = Map::new();
    t.insert(name.into(), schema);
    t
}

#[test]
fn a_value_is_checked_against_its_type() {
    let t = Map::new();
    assert!(check(&json!({ "type": "string" }), &json!("x"), &t).is_ok());
    assert!(check(&json!({ "type": "string" }), &json!(1), &t).is_err());
    assert!(check(&json!({ "type": "integer" }), &json!(3), &t).is_ok());
    assert!(check(&json!({ "type": "integer" }), &json!(3.5), &t).is_err());
    assert!(check(&json!({ "type": "number" }), &json!(3.5), &t).is_ok());
    assert!(check(&json!({ "type": "boolean" }), &json!(null), &t).is_err());
    assert!(check(&json!({}), &json!({ "anything": [1, "two"] }), &t).is_ok(), "an empty schema takes any value");
}

#[test]
fn a_list_of_types_takes_any_of_them() {
    let t = Map::new();
    let s = json!({ "type": ["string", "null"] });
    assert!(check(&s, &json!(null), &t).is_ok());
    assert!(check(&s, &json!("x"), &t).is_ok());
    assert!(check(&s, &json!(false), &t).is_err());
}

#[test]
fn an_object_has_what_it_requires_and_nothing_it_doesnt_name() {
    let t = Map::new();
    let s = obj(json!({ "a": { "type": "integer" }, "b": { "type": "string" } }), &["a"]);
    assert!(check(&s, &json!({ "a": 1 }), &t).is_ok());
    assert!(check(&s, &json!({ "a": 1, "b": "x" }), &t).is_ok());
    let missing = check(&s, &json!({ "b": "x" }), &t).unwrap_err();
    assert!(missing.contains("a is missing"), "{missing}");
    let extra = check(&s, &json!({ "a": 1, "c": 2 }), &t).unwrap_err();
    assert!(extra.contains("$.c"), "{extra}");
    let wrong = check(&s, &json!({ "a": "1" }), &t).unwrap_err();
    assert!(wrong.starts_with("$.a"), "{wrong}");
    // Open, and with a schema for what it doesn't name.
    assert!(check(&open(json!({}), &[]), &json!({ "c": 2 }), &t).is_ok());
    let map = json!({ "type": "object", "additionalProperties": { "type": "string" } });
    assert!(check(&map, &json!({ "q": "x" }), &t).is_ok());
    assert!(check(&map, &json!({ "q": 1 }), &t).is_err());
}

#[test]
fn each_item_of_a_list_is_checked() {
    let t = Map::new();
    let s = list(json!({ "type": "integer" }));
    assert!(check(&s, &json!([1, 2]), &t).is_ok());
    let e = check(&s, &json!([1, "2"]), &t).unwrap_err();
    assert!(e.starts_with("$[1]"), "{e}");
}

#[test]
fn an_enum_takes_only_its_values() {
    let t = Map::new();
    assert!(check(&one_of(&["a", "b"]), &json!("a"), &t).is_ok());
    assert!(check(&one_of(&["a", "b"]), &json!("c"), &t).is_err());
    let nullable = json!({ "type": ["string", "null"], "enum": ["a", null] });
    assert!(check(&nullable, &json!(null), &t).is_ok());
    assert!(check(&nullable, &json!("later"), &t).is_err());
}

#[test]
fn any_of_takes_one_branch_and_all_of_needs_every_one() {
    let t = Map::new();
    let either = json!({ "anyOf": [{ "type": "string" }, { "type": "integer" }] });
    assert!(check(&either, &json!(1), &t).is_ok());
    assert!(check(&either, &json!(true), &t).is_err());
    let both = json!({ "allOf": [open(json!({ "a": { "type": "integer" } }), &["a"]), open(json!({ "b": { "type": "string" } }), &["b"])] });
    assert!(check(&both, &json!({ "a": 1, "b": "x" }), &t).is_ok());
    assert!(check(&both, &json!({ "a": 1 }), &t).is_err());
}

#[test]
fn a_ref_reads_the_named_type() {
    let t = types_with("Thing", obj(json!({ "n": { "type": "integer" } }), &["n"]));
    assert!(check(&r("Thing"), &json!({ "n": 1 }), &t).is_ok());
    assert!(check(&list(r("Thing")), &json!([{ "n": "1" }]), &t).is_err());
    assert!(check(&or_null(r("Thing")), &json!(null), &t).is_ok());
    let e = check(&r("Other"), &json!({}), &t).unwrap_err();
    assert!(e.contains("no type Other"), "{e}");
}

/// A tagged union's variants tell its values apart by the tag, as serde writes them.
#[test]
fn a_tagged_union_is_told_apart_by_its_tag() {
    let t = types();
    assert!(check(&r("ShareBlocked"), &json!({ "kind": "locked" }), &t).is_ok());
    assert!(check(&r("ShareBlocked"), &json!({ "kind": "no_gas", "have": 0.1, "need": 1.0, "message": "m" }), &t).is_ok());
    assert!(check(&r("ShareBlocked"), &json!({ "kind": "no_gas" }), &t).is_err());
    let route = json!({ "id": "r", "site": "a.example", "what": "w", "share": null, "passed": 0, "days": 0, "why": "not_run_yet" });
    assert!(check(&r("ShareRoute"), &route, &t).is_ok());
    let blocked = json!({ "id": "r", "site": "a.example", "what": "w", "share": true, "passed": 3, "days": 1, "why": "blocked", "reason": { "kind": "network_off" } });
    assert!(check(&r("ShareRoute"), &blocked, &t).is_ok());
    assert!(check(&r("ShareRoute"), &json!({ "id": "r", "why": "listed" }), &t).is_err());
}

/// Every type names itself, and every type a schema refers to is one of them.
#[test]
fn every_ref_names_a_type() {
    let t = types();
    let names: Vec<&String> = t.keys().collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted, "sorted by name");
    let mut used = std::collections::BTreeSet::new();
    for (name, schema) in &t {
        assert_eq!(schema["title"], json!(name));
        refs(schema, &mut used);
    }
    refs(&settings(true), &mut used);
    let missing: Vec<&String> = used.iter().filter(|n| !t.contains_key(*n)).collect();
    assert!(missing.is_empty(), "{missing:?}");
}
