//! Code Mode (`tools.code-mode`): an agent explores the node's route tools and chains their calls with code the node
//! runs in its sandbox on this machine, so neither the catalog nor the steps between calls pass through the agent's
//! context. `unbrowse_tools` searches the catalog (words, a name, or a function over it); `unbrowse_run` runs a
//! function that calls `unbrowse.<tool>(inputs)`, `unbrowse.do(...)`, `unbrowse.call(...)` and `unbrowse.search(...)`,
//! each the node's own primitive run for the calling agent, with every check it has.

use super::*;

/// How long a search's code may run.
const SEARCH_WALL: std::time::Duration = std::time::Duration::from_secs(10);
/// How long a run may take unless the agent says (`timeout_ms`), and the most it may say.
const RUN_WALL_MS: u64 = 60_000;
const RUN_WALL_MAX_MS: u64 = 300_000;
/// How many tools a search by words answers with.
const FOUND_MAX: usize = 10;

/// The primitives code may call, by the name it calls them by. Nothing that drives a browser, changes a route or asks
/// the owner on its own: those need the agent in the loop.
const CALLABLE: &[(&str, &str)] = &[("do", "unbrowse_do"), ("call", "unbrowse_call"), ("search", "unbrowse_search")];

pub(super) async fn do_tools(args: Value) -> Result<Value, Fail> {
    let catalog = tokio::task::spawn_blocking(route_tools::kept).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let name = text_arg(&args, "name");
    if !name.trim().is_empty() {
        return match catalog.iter().find(|t| t.name == name.trim()) {
            Some(t) => Ok(json!({ "tools": [route_tools::entry(t)], "total": catalog.len() })),
            None => Err((StatusCode::NOT_FOUND, format!("no tool {}: unbrowse_tools with words lists the ones there are", name.trim()))),
        };
    }
    let code = text_arg(&args, "code");
    if !code.trim().is_empty() {
        let entries = Value::Array(catalog.iter().map(route_tools::entry).collect());
        let run = tokio::task::spawn_blocking(move || {
            let mut none = |_: &str, _: &Value| -> Result<Value, String> { Err("a search calls no tool: unbrowse_run calls them".into()) };
            unbrowse_learn::sandbox::run_agent_code(&code, Some(&entries), &mut none, SEARCH_WALL)
        });
        let ran = run.await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?.map_err(|why| (StatusCode::UNPROCESSABLE_ENTITY, why))?;
        return Ok(json!({ "value": ran["value"], "logs": ran["logs"], "total": catalog.len() }));
    }
    let query = text_arg(&args, "query");
    let tools: Vec<Value> = if query.trim().is_empty() { catalog.iter().take(FOUND_MAX * 5).map(route_tools::entry).collect() } else { route_tools::found(&catalog, &query, FOUND_MAX) };
    Ok(json!({ "tools": tools, "total": catalog.len() }))
}

pub(super) async fn do_run(node: &Arc<Node>, a: &Agent, args: Value) -> Result<Value, Fail> {
    let code = text_arg(&args, "code");
    if code.trim().is_empty() {
        return Err((StatusCode::BAD_REQUEST, "unbrowse_run needs code: an async function, as (async () => { ... })".into()));
    }
    let wall = std::time::Duration::from_millis(args.get("timeout_ms").and_then(Value::as_u64).unwrap_or(RUN_WALL_MS).clamp(1_000, RUN_WALL_MAX_MS));
    let (node, a) = (node.clone(), a.clone());
    let handle = tokio::runtime::Handle::current();
    let started = std::time::Instant::now();
    let ran = tokio::task::spawn_blocking(move || {
        let mut calls = Vec::new();
        let mut line = |name: &str, args: &Value| -> Result<Value, String> {
            let (tool, args) = match CALLABLE.iter().find(|(n, _)| *n == name) {
                Some((_, tool)) => (*tool, args.clone()),
                None => match route_tools::route_for(name) {
                    Some(route) => ("unbrowse_call", route_tools::as_call(&route, args)),
                    None => return Err(format!("no tool {name}: unbrowse_tools lists them")),
                },
            };
            let p = PRIMITIVES.iter().find(|p| p.tool == tool).ok_or_else(|| format!("no primitive {tool}"))?;
            calls.push(name.to_string());
            handle.block_on(run_primitive(p, &node, &a, args, p.tool)).map_err(|f| f.error)
        };
        let r = unbrowse_learn::sandbox::run_agent_code(&code, None, &mut line, wall);
        (r, calls)
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let (r, calls) = ran;
    let ms = started.elapsed().as_millis() as u64;
    match r {
        Ok(v) => Ok(json!({ "ok": true, "value": v["value"], "logs": v["logs"], "calls": calls, "ms": ms })),
        Err(why) => Err((StatusCode::UNPROCESSABLE_ENTITY, format!("{why} (after {} call(s): {})", calls.len(), calls.join(", ")))),
    }
}
