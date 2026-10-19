//! Command timeouts: how long a CDP command may take before the caller gives up.

use std::time::Duration;

use serde_json::Value;

/// The read timeout for one command: its own timeout (or a drag's duration)
/// plus generous slack, floored at 30s — a page can take its time.
pub fn read_timeout_for(cmd: &Value) -> Duration {
    let mut op_ms = cmd.get("timeout").and_then(|v| v.as_u64()).unwrap_or(0);
    if cmd.get("action").and_then(Value::as_str) == Some("mousemove") {
        op_ms = op_ms.max(cmd.get("duration").and_then(Value::as_u64).unwrap_or(0));
    }
    Duration::from_millis(op_ms.saturating_add(10_000).max(30_000))
}
