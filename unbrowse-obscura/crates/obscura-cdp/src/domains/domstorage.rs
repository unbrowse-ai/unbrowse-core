//! DOMStorage: a page's localStorage and sessionStorage, read and written from CDP. Clients that hand a session
//! back after a walk (cookies plus the tokens a site keeps in Web Storage) read it here, as they do from Chrome.

use serde_json::{json, Value};

use crate::dispatch::CdpContext;

/// The origin a `StorageId` names, as the stores key it: `https://example.com`. Chrome sends either
/// `securityOrigin` (`https://example.com`) or `storageKey` (`https://example.com/`).
fn origin_of(params: &Value) -> Result<(String, bool), String> {
    let id = params.get("storageId").ok_or("DOMStorage requires storageId")?;
    let local = id.get("isLocalStorage").and_then(Value::as_bool).ok_or("storageId requires isLocalStorage")?;
    let named = id
        .get("storageKey")
        .or_else(|| id.get("securityOrigin"))
        .and_then(Value::as_str)
        .ok_or("storageId requires securityOrigin or storageKey")?;
    let origin = match url::Url::parse(named) {
        Ok(url) if url.origin().is_tuple() => url.origin().ascii_serialization(),
        _ => named.trim_end_matches('/').to_string(),
    };
    Ok((origin, local))
}

pub async fn handle(
    method: &str,
    params: &Value,
    ctx: &mut CdpContext,
    session_id: &Option<String>,
) -> Result<Value, String> {
    match method {
        "enable" | "disable" => Ok(json!({})),
        "getDOMStorageItems" | "setDOMStorageItem" | "removeDOMStorageItem" | "clear" => {
            let (origin, local) = origin_of(params)?;
            let page = ctx.get_session_page(session_id).ok_or("DOMStorage needs a page session")?;
            let store = if local { &*page.context.local_storage } else { page.session_storage() };
            match method {
                "getDOMStorageItems" => {
                    let entries: Vec<Value> = store.snapshot(&origin).into_iter().map(|(k, v)| json!([k, v])).collect();
                    Ok(json!({ "entries": entries }))
                }
                "setDOMStorageItem" => {
                    let key = params.get("key").and_then(Value::as_str).ok_or("setDOMStorageItem requires key")?;
                    let value = params.get("value").and_then(Value::as_str).ok_or("setDOMStorageItem requires value")?;
                    if store.set(&origin, key.to_string(), value.to_string()) {
                        Ok(json!({}))
                    } else {
                        Err("DOMStorage quota exceeded".to_string())
                    }
                }
                "removeDOMStorageItem" => {
                    let key = params.get("key").and_then(Value::as_str).ok_or("removeDOMStorageItem requires key")?;
                    store.remove(&origin, key);
                    Ok(json!({}))
                }
                _ => {
                    store.clear(&origin);
                    Ok(json!({}))
                }
            }
        }
        _ => Err(format!("Unknown DOMStorage method: {}", method)),
    }
}
