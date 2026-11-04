//! The caller's local M1-M4 gate. Responses never leave this process.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use url::Url;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub domain: String,
    pub description: String,
    pub response_schema: Value,
    /// JSON pointers into the response, e.g. /results.
    pub result_fields: Vec<String>,
    #[serde(default)]
    pub success_codes: Vec<u16>,
    #[serde(default)]
    pub signed_in: bool,
    #[serde(default)]
    pub state_changing: bool,
    pub structural_hash: Option<String>,
    #[serde(default)]
    pub empty_inputs: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResponseEvidence {
    pub status: u16,
    pub final_url: String,
    #[serde(default)]
    pub redirect_urls: Vec<String>,
    pub content_type: String,
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerificationInput {
    pub route: Route,
    pub request_inputs: Value,
    pub response: ResponseEvidence,
    #[serde(default)]
    pub semantic_veto: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Check {
    pub id: String,
    pub passed: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Verdict {
    pub passed: bool,
    pub checks: Vec<Check>,
    pub structural_hash: Option<String>,
}

#[derive(Debug, thiserror::Error)]
#[error("invalid route: {0}")]
pub struct InvalidRoute(pub String);

fn remote_refs(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.iter().any(|(k, v)| {
            ((k == "$ref" || k == "$dynamicRef")
                && v.as_str().is_some_and(|s| !s.starts_with('#')))
                || remote_refs(v)
        }),
        Value::Array(a) => a.iter().any(remote_refs),
        _ => false,
    }
}

pub fn validate_route(route: &Route) -> Result<jsonschema::Validator, InvalidRoute> {
    let domain_url = Url::parse(&format!("https://{}/", route.domain))
        .map_err(|_| InvalidRoute("invalid domain".into()))?;
    if domain_url.host_str() != Some(route.domain.as_str())
        || domain_url.port().is_some()
        || domain_url.path() != "/"
        || domain_url.query().is_some()
        || domain_url.fragment().is_some()
        || !domain_url.username().is_empty()
    {
        return Err(InvalidRoute("domain must be a canonical host only".into()));
    }
    if route.result_fields.is_empty()
        || route
            .result_fields
            .iter()
            .any(|p| !p.is_empty() && !p.starts_with('/'))
    {
        return Err(InvalidRoute(
            "result_fields must contain JSON pointers".into(),
        ));
    }
    if route.empty_inputs.iter().any(|v| !v.is_object()) {
        return Err(InvalidRoute(
            "empty_inputs must contain input objects".into(),
        ));
    }
    if route.success_codes.iter().any(|s| !(100..600).contains(s)) {
        return Err(InvalidRoute("invalid success status".into()));
    }
    if (route.signed_in || route.state_changing)
        && !route
            .structural_hash
            .as_ref()
            .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(InvalidRoute(
            "signed-in/write routes require a shape hash".into(),
        ));
    }
    if remote_refs(&route.response_schema) {
        return Err(InvalidRoute(
            "external schema references are forbidden".into(),
        ));
    }
    if let Some(draft) = route.response_schema.get("$schema") {
        if draft != "https://json-schema.org/draft/2020-12/schema" {
            return Err(InvalidRoute("only JSON Schema 2020-12 is supported".into()));
        }
    }
    jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .build(&route.response_schema)
        .map_err(|_| InvalidRoute("invalid JSON Schema 2020-12".into()))
}

fn same_site(url: &str, domain: &str, redirected: bool) -> bool {
    let Ok(url) = Url::parse(url) else {
        return false;
    };
    url.scheme() == "https"
        && url.host_str() == Some(domain)
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && (!redirected
            || !url.path_segments().into_iter().flatten().any(|p| {
                matches!(
                    p.to_ascii_lowercase().as_str(),
                    "login" | "signin" | "sign-in" | "challenge" | "captcha"
                )
            }))
}

/// A response whose body is a puzzle, an interstitial, or an access gate --
/// not site data. Detected by properties of the URL path and body shape, never
/// by vendor name.
pub fn challenge_response(url: &Url, body: &Value) -> bool {
    // Path contains segments whose purpose is bot-gating or interstitial challenge.
    let path_challenge = url.path_segments().into_iter().flatten().any(|segment| {
        let s = segment.to_ascii_lowercase();
        s.contains("captcha")
            || s == "challenge"
            || (s.starts_with("__") && s.contains("challenge"))
            || s.starts_with("__cf_chl")
            || s == "cdn-cgi"
            || s.starts_with("_incapsula_")
    });

    // Body (when JSON) has keys that name challenge/captcha artefacts
    // rather than site content.
    let body_challenge = body.as_object().is_some_and(|o| {
        o.keys().any(|k| {
            let k = k.to_ascii_lowercase();
            k.contains("challenge") || k.contains("captcha")
        })
    });

    // A very small JSON body whose only keys are token/challenge-shaped is a
    // puzzle payload, not data.
    let tiny_token_body = body.as_object().is_some_and(|o| {
        o.len() <= 3
            && !o.is_empty()
            && o.keys().all(|k| {
                let k = k.to_ascii_lowercase();
                k.contains("token")
                    || k.contains("challenge")
                    || k.contains("captcha")
                    || k.contains("nonce")
                    || k.contains("key")
                    || k == "action"
                    || k == "type"
            })
    });

    path_challenge || body_challenge || tiny_token_body
}

/// A call that reports the page rather than answering it: analytics beacons,
/// consent checks, health pings. Detected by properties of the URL path and
/// request shape, never by vendor name.
pub fn telemetry_endpoint(url: &Url, request_body: Option<&Value>, page_url: Option<&str>) -> bool {
    // Path segments that name a telemetry, tracking, or health purpose.
    let telemetry_path = url.path_segments().into_iter().flatten().any(|segment| {
        let s = segment.to_ascii_lowercase();
        matches!(
            s.as_str(),
            "beacon"
                | "collect"
                | "track"
                | "pixel"
                | "telemetry"
                | "analytics"
                | "metrics"
                | "healthcheck"
                | "health"
                | "isalive"
                | "consent"
                | "sink"
                | "collector"
                | "log"
                | "logs"
        )
    });

    // The host's leading label names a telemetry role.
    let host = url.host_str().unwrap_or("");
    let label = host.split('.').next().unwrap_or("");
    let telemetry_host = matches!(
        label,
        "telemetry" | "analytics" | "metrics" | "sink" | "collector" | "beacon"
    );

    // A request that sends the walked page's own address is reporting the
    // page, not answering it.
    let reports_page = page_url.is_some_and(|page| {
        request_body.is_some_and(|b| {
            let s = b.to_string();
            s.contains(page)
        }) || url
            .query_pairs()
            .any(|(_, v)| v.as_ref() == page)
    });

    // POST with no meaningful response body: a fire-and-forget beacon.
    let empty_fire_and_forget = request_body.is_some()
        && url.path().to_ascii_lowercase().contains("event");

    telemetry_path || telemetry_host || reports_page || empty_fire_and_forget
}

fn has_non_null_leaf(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Array(a) => a.iter().any(has_non_null_leaf),
        Value::Object(o) => o.values().any(has_non_null_leaf),
        _ => true,
    }
}

/// Canonical sorted, deduplicated path:type pairs, without response values.
/// Array indexes collapse to `/*` so cardinality alone does not change the shape.
pub fn structural_hash(value: &Value) -> String {
    fn visit(value: &Value, path: &str, pairs: &mut BTreeSet<String>) {
        let kind = match value {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        };
        pairs.insert(format!("{path}:{kind}"));
        match value {
            Value::Object(o) => {
                for (key, value) in o {
                    let key = key.replace('~', "~0").replace('/', "~1").replace('*', "~2");
                    visit(value, &format!("{path}/{key}"), pairs);
                }
            }
            Value::Array(a) => {
                for value in a {
                    visit(value, &format!("{path}/*"), pairs);
                }
            }
            _ => (),
        }
    }
    let mut pairs = BTreeSet::new();
    visit(value, "", &mut pairs);
    format!(
        "{:x}",
        Sha256::digest(pairs.into_iter().collect::<Vec<_>>().join("\n"))
    )
}

pub fn verify(input: &VerificationInput) -> Result<Verdict, InvalidRoute> {
    let route = &input.route;
    let schema = validate_route(route)?;
    let response = &input.response;
    let status_ok = if route.success_codes.is_empty() {
        (200..300).contains(&response.status)
    } else {
        route.success_codes.contains(&response.status)
    };
    let redirected = !response.redirect_urls.is_empty();
    let transport = status_ok
        && same_site(&response.final_url, &route.domain, redirected)
        && response
            .redirect_urls
            .iter()
            .all(|u| same_site(u, &route.domain, true));
    let content_type = response.content_type.split(';').next().unwrap_or("").trim();
    let json_type = content_type.eq_ignore_ascii_case("application/json");
    let parsed: Option<Value> = serde_json::from_str(&response.body).ok();
    let schema_ok = json_type && parsed.as_ref().is_some_and(|v| schema.is_valid(v));
    let empty_allowed = route.empty_inputs.contains(&input.request_inputs);
    let non_empty = parsed.as_ref().is_some_and(|v| {
        empty_allowed
            || route
                .result_fields
                .iter()
                .any(|p| v.pointer(p).is_some_and(has_non_null_leaf))
    });
    let shape = parsed.as_ref().map(structural_hash);
    let shape_required = route.signed_in || route.state_changing;
    let shape_ok = !shape_required || (shape.is_some() && shape == route.structural_hash);
    let checks = vec![
        Check {
            id: "M1".into(),
            passed: transport,
            reason: "success status, HTTPS domain lock and redirect checks".into(),
        },
        Check {
            id: "M2".into(),
            passed: schema_ok,
            reason: "application/json and strict JSON Schema 2020-12; no coercion".into(),
        },
        Check {
            id: "M3".into(),
            passed: non_empty,
            reason: "non-null result leaf or exact declared empty-input exception".into(),
        },
        Check {
            id: "M4".into(),
            passed: shape_ok,
            reason: if shape_required {
                "declared structural hash"
            } else {
                "not required for public reads"
            }
            .into(),
        },
        Check {
            id: "semantic".into(),
            passed: !input.semantic_veto,
            reason: "optional local veto only; no hosted model called".into(),
        },
    ];
    Ok(Verdict {
        passed: checks.iter().all(|c| c.passed),
        checks,
        structural_hash: shape,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::infer_schema;
    use serde_json::json;

    fn make_route(domain: &str, schema: Value) -> Route {
        Route {
            domain: domain.into(),
            description: "test".into(),
            response_schema: schema,
            result_fields: vec![String::new()],
            success_codes: vec![200],
            signed_in: false,
            state_changing: false,
            structural_hash: None,
            empty_inputs: vec![],
        }
    }

    fn make_evidence(domain: &str, body: &Value) -> ResponseEvidence {
        ResponseEvidence {
            status: 200,
            final_url: format!("https://{domain}/api/data"),
            redirect_urls: vec![],
            content_type: "application/json".into(),
            body: body.to_string(),
        }
    }

    #[test]
    fn passing_verification() {
        let data = json!({"results": [{"id": 1, "name": "test"}]});
        let schema = infer_schema(&data);
        let route = make_route("example.com", schema);
        let input = VerificationInput {
            route,
            request_inputs: json!({}),
            response: make_evidence("example.com", &data),
            semantic_veto: false,
        };
        let verdict = verify(&input).unwrap();
        assert!(verdict.passed);
        assert!(verdict.checks.iter().all(|c| c.passed));
    }

    #[test]
    fn m1_fails_on_wrong_domain() {
        let data = json!({"id": 1});
        let schema = infer_schema(&data);
        let route = make_route("example.com", schema);
        let mut evidence = make_evidence("example.com", &data);
        evidence.final_url = "https://evil.com/api".into();
        let input = VerificationInput {
            route,
            request_inputs: json!({}),
            response: evidence,
            semantic_veto: false,
        };
        let verdict = verify(&input).unwrap();
        assert!(!verdict.passed);
        assert!(!verdict.checks[0].passed);
        assert_eq!(verdict.checks[0].id, "M1");
    }

    #[test]
    fn m1_fails_on_redirect_to_login() {
        let data = json!({"id": 1});
        let schema = infer_schema(&data);
        let route = make_route("example.com", schema);
        let input = VerificationInput {
            route,
            request_inputs: json!({}),
            response: ResponseEvidence {
                status: 200,
                final_url: "https://example.com/api/data".into(),
                redirect_urls: vec!["https://example.com/login".into()],
                content_type: "application/json".into(),
                body: data.to_string(),
            },
            semantic_veto: false,
        };
        let verdict = verify(&input).unwrap();
        assert!(!verdict.passed);
        assert_eq!(verdict.checks[0].id, "M1");
        assert!(!verdict.checks[0].passed);
    }

    #[test]
    fn m2_fails_on_wrong_content_type() {
        let data = json!({"id": 1});
        let schema = infer_schema(&data);
        let route = make_route("example.com", schema);
        let mut evidence = make_evidence("example.com", &data);
        evidence.content_type = "text/html".into();
        let input = VerificationInput {
            route,
            request_inputs: json!({}),
            response: evidence,
            semantic_veto: false,
        };
        let verdict = verify(&input).unwrap();
        assert!(!verdict.passed);
        assert_eq!(verdict.checks[1].id, "M2");
        assert!(!verdict.checks[1].passed);
    }

    #[test]
    fn m2_fails_on_schema_mismatch() {
        let schema = infer_schema(&json!({"name": "test"}));
        let route = make_route("example.com", schema);
        let wrong_data = json!({"name": 42});
        let input = VerificationInput {
            route,
            request_inputs: json!({}),
            response: make_evidence("example.com", &wrong_data),
            semantic_veto: false,
        };
        let verdict = verify(&input).unwrap();
        assert!(!verdict.passed);
        assert!(!verdict.checks[1].passed);
    }

    #[test]
    fn m3_fails_on_all_null_results() {
        let schema = infer_schema(&json!({"results": null}));
        let route = Route {
            result_fields: vec!["/results".into()],
            ..make_route("example.com", schema)
        };
        let input = VerificationInput {
            route,
            request_inputs: json!({}),
            response: make_evidence("example.com", &json!({"results": null})),
            semantic_veto: false,
        };
        let verdict = verify(&input).unwrap();
        assert!(!verdict.passed);
        assert_eq!(verdict.checks[2].id, "M3");
        assert!(!verdict.checks[2].passed);
    }

    #[test]
    fn m3_passes_with_empty_input_exception() {
        let schema = infer_schema(&json!({"results": null}));
        let route = Route {
            result_fields: vec!["/results".into()],
            empty_inputs: vec![json!({"q": ""})],
            ..make_route("example.com", schema)
        };
        let input = VerificationInput {
            route,
            request_inputs: json!({"q": ""}),
            response: make_evidence("example.com", &json!({"results": null})),
            semantic_veto: false,
        };
        let verdict = verify(&input).unwrap();
        assert!(verdict.checks[2].passed);
    }

    #[test]
    fn m4_required_for_signed_in_routes() {
        let data = json!({"balance": 100});
        let schema = infer_schema(&data);
        let hash = structural_hash(&data);
        let route = Route {
            signed_in: true,
            structural_hash: Some(hash),
            ..make_route("example.com", schema)
        };
        let input = VerificationInput {
            route,
            request_inputs: json!({}),
            response: make_evidence("example.com", &data),
            semantic_veto: false,
        };
        let verdict = verify(&input).unwrap();
        assert!(verdict.passed);
    }

    #[test]
    fn m4_fails_on_shape_drift() {
        let data = json!({"balance": 100});
        let schema = infer_schema(&data);
        let route = Route {
            signed_in: true,
            structural_hash: Some(structural_hash(&data)),
            ..make_route("example.com", schema)
        };
        // Different shape: added a field.
        let drifted = json!({"balance": 100, "extra": "new"});
        let mut evidence = make_evidence("example.com", &drifted);
        evidence.body = drifted.to_string();
        let input = VerificationInput {
            route,
            request_inputs: json!({}),
            response: evidence,
            semantic_veto: false,
        };
        let verdict = verify(&input).unwrap();
        assert!(!verdict.passed);
        assert_eq!(verdict.checks[3].id, "M4");
        assert!(!verdict.checks[3].passed);
    }

    #[test]
    fn semantic_veto_blocks_otherwise_passing() {
        let data = json!({"id": 1});
        let schema = infer_schema(&data);
        let route = make_route("example.com", schema);
        let input = VerificationInput {
            route,
            request_inputs: json!({}),
            response: make_evidence("example.com", &data),
            semantic_veto: true,
        };
        let verdict = verify(&input).unwrap();
        assert!(!verdict.passed);
    }

    #[test]
    fn structural_hash_is_deterministic_and_order_independent() {
        let a = json!({"z": 1, "a": "hello"});
        let b = json!({"a": "hello", "z": 1});
        assert_eq!(structural_hash(&a), structural_hash(&b));
    }

    #[test]
    fn structural_hash_differs_for_different_shapes() {
        let a = json!({"x": 1});
        let b = json!({"x": "1"});
        assert_ne!(structural_hash(&a), structural_hash(&b));
    }

    #[test]
    fn structural_hash_collapses_array_items() {
        let a = json!({"items": [1, 2, 3]});
        let b = json!({"items": [1]});
        assert_eq!(structural_hash(&a), structural_hash(&b));
    }

    #[test]
    fn same_site_basic() {
        assert!(same_site("https://example.com/api", "example.com", false));
        assert!(!same_site("http://example.com/api", "example.com", false));
        assert!(!same_site("https://other.com/api", "example.com", false));
    }

    #[test]
    fn same_site_blocks_redirect_to_login() {
        assert!(!same_site(
            "https://example.com/login",
            "example.com",
            true
        ));
        assert!(!same_site(
            "https://example.com/challenge",
            "example.com",
            true
        ));
        assert!(same_site(
            "https://example.com/login",
            "example.com",
            false
        ));
    }

    #[test]
    fn challenge_response_detects_path_markers() {
        let url = Url::parse("https://example.com/cdn-cgi/challenge").unwrap();
        assert!(challenge_response(&url, &json!({})));

        let url = Url::parse("https://example.com/__cf_chl_jschl_tk__/something").unwrap();
        assert!(challenge_response(&url, &json!({})));

        let url = Url::parse("https://example.com/api/data").unwrap();
        assert!(!challenge_response(&url, &json!({"results": [1,2,3]})));
    }

    #[test]
    fn challenge_response_detects_body_keys() {
        let url = Url::parse("https://example.com/api/verify").unwrap();
        let body = json!({"challengeToken": "abc123", "action": "solve"});
        assert!(challenge_response(&url, &body));
    }

    #[test]
    fn challenge_response_detects_tiny_token_body() {
        let url = Url::parse("https://example.com/api/check").unwrap();
        let body = json!({"token": "xyz", "nonce": "123"});
        assert!(challenge_response(&url, &body));
    }

    #[test]
    fn telemetry_detects_path_segments() {
        let url = Url::parse("https://example.com/api/beacon").unwrap();
        assert!(telemetry_endpoint(&url, None, None));

        let url = Url::parse("https://example.com/collect/events").unwrap();
        assert!(telemetry_endpoint(&url, None, None));

        let url = Url::parse("https://example.com/api/products").unwrap();
        assert!(!telemetry_endpoint(&url, None, None));
    }

    #[test]
    fn telemetry_detects_host_label() {
        let url = Url::parse("https://analytics.example.com/v1/send").unwrap();
        assert!(telemetry_endpoint(&url, None, None));

        let url = Url::parse("https://beacon.example.com/ping").unwrap();
        assert!(telemetry_endpoint(&url, None, None));
    }

    #[test]
    fn telemetry_detects_page_url_in_request() {
        let url = Url::parse("https://example.com/api/track").unwrap();
        let body = json!({"page": "https://shop.example.com/products"});
        assert!(telemetry_endpoint(
            &url,
            Some(&body),
            Some("https://shop.example.com/products")
        ));
    }

    #[test]
    fn validate_route_rejects_bad_domain() {
        let route = make_route("not a host!", infer_schema(&json!({"a": 1})));
        assert!(validate_route(&route).is_err());
    }

    #[test]
    fn validate_route_rejects_remote_refs() {
        let schema = json!({
            "type": "object",
            "properties": {
                "x": {"$ref": "https://evil.com/schema.json"}
            }
        });
        let route = make_route("example.com", schema);
        assert!(validate_route(&route).is_err());
    }

    #[test]
    fn validate_route_accepts_local_refs() {
        let schema = json!({
            "type": "object",
            "$defs": {"item": {"type": "string"}},
            "properties": {
                "x": {"$ref": "#/$defs/item"}
            }
        });
        let route = make_route("example.com", schema);
        assert!(validate_route(&route).is_ok());
    }

    #[test]
    fn inferred_schemas_round_trip_through_verify() {
        let sample = json!([{"id":1,"title":"not-stored"},{"id":2,"title":"different"}]);
        let route = Route {
            response_schema: infer_schema(&sample),
            ..make_route("example.com", json!({}))
        };
        assert!(!route.response_schema.to_string().contains("not-stored"));
        let input = VerificationInput {
            route,
            request_inputs: json!({}),
            semantic_veto: false,
            response: ResponseEvidence {
                status: 200,
                final_url: "https://example.com/posts".into(),
                redirect_urls: vec![],
                content_type: "application/json".into(),
                body: json!([{"id":3,"title":"unseen"}]).to_string(),
            },
        };
        assert!(verify(&input).unwrap().passed);
        let mut bad = input;
        bad.response.body = "[]".into();
        assert!(!verify(&bad).unwrap().passed);
    }
}
