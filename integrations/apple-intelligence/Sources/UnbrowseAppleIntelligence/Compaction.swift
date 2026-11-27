import Foundation

/// Shapes Unbrowse JSON responses so they fit cleanly inside Apple Intelligence's
/// on-device Foundation Model context window (4,096 tokens) without dropping the data
/// that matters most.
public enum ResponseCompactor {
    /// Conservative character budget per tool call (~900 tokens) so a multi-step
    /// on-device session still has room for instructions, schema, prompt, and reply.
    public static let defaultMaxChars = 3_600

    /// Envelope fields the local node returns alongside `data` that waste tokens in a 4K on-device window.
    /// Never strip `possible_commit` or `retry`: they warn the model not to repeat a write that may have landed.
    private static let lowSignalEnvelopeKeys: Set<String> = [
        "fields", "outcome_from", "paid_unb", "paid_usdc",
        "truncated", "browser", "ask", "ms", "also_sends", "inputs_schema",
    ]

    /// Compact a raw JSON payload into concise, readable JSON within `maxChars`.
    public static func compactJSON(_ data: Data, maxChars: Int = defaultMaxChars) -> String {
        guard let parsed = try? JSONSerialization.jsonObject(with: data) else {
            let text = String(data: data, encoding: .utf8) ?? ""
            return truncate(text, maxChars: maxChars)
        }
        let focused = focusNodeEnvelope(parsed)
        let pruned = prune(focused, maxArrayItems: 10, maxStringChars: 360, maxDepth: 6)
        if let serialized = try? JSONSerialization.data(withJSONObject: pruned, options: [.sortedKeys]),
           let text = String(data: serialized, encoding: .utf8),
           text.count <= maxChars
        {
            return text
        }
        let tighter = prune(focused, maxArrayItems: 5, maxStringChars: 160, maxDepth: 4)
        if let serialized = try? JSONSerialization.data(withJSONObject: tighter, options: [.sortedKeys]),
           let text = String(data: serialized, encoding: .utf8)
        {
            return truncate(text, maxChars: maxChars)
        }
        return truncate(String(data: data, encoding: .utf8) ?? "", maxChars: maxChars)
    }

    /// Unwrap verbose node envelopes (`{how, route, result: {ok, data, ...}}`) so the on-device
    /// model sees the site's actual `data` first instead of burning tokens on metadata, while
    /// always preserving safety fields (`ok`, `error`, `possible_commit`, `retry`).
    private static func focusNodeEnvelope(_ value: Any) -> Any {
        guard let dict = value as? [String: Any] else { return value }
        if let result = dict["result"] as? [String: Any] {
            var slim: [String: Any] = [:]
            if let data = result["data"] { slim["data"] = data }
            if let ok = result["ok"] { slim["ok"] = ok }
            if let how = dict["how"] { slim["how"] = how }
            if let route = dict["route"] as? [String: Any], let id = route["id"] {
                slim["route_id"] = id
            } else if let id = dict["route_id"] {
                slim["route_id"] = id
            }
            if let err = result["error"], !(err is NSNull) { slim["error"] = err }
            if let pc = result["possible_commit"] ?? dict["possible_commit"], !(pc is NSNull) {
                slim["possible_commit"] = pc
            }
            if let retry = result["retry"] ?? dict["retry"], !(retry is NSNull) {
                slim["retry"] = retry
            }
            if !slim.isEmpty { return slim }
        }
        if dict["data"] != nil || dict["possible_commit"] != nil || dict["retry"] != nil {
            var slim: [String: Any] = [:]
            for (k, v) in dict where !lowSignalEnvelopeKeys.contains(k) {
                if v is NSNull { continue }
                slim[k] = v
            }
            return slim
        }
        return value
    }

    public static func truncate(_ text: String, maxChars: Int) -> String {
        guard text.count > maxChars, maxChars > 40 else { return text }
        let cut = maxChars - 32
        let prefix = String(text.prefix(cut))
        return "\(prefix)… [truncated, \(text.count) chars total]"
    }

    private static func prune(
        _ value: Any,
        maxArrayItems: Int,
        maxStringChars: Int,
        maxDepth: Int,
        depth: Int = 0
    ) -> Any {
        if depth >= maxDepth {
            if value is [Any] { return "[array]" }
            if value is [String: Any] { return "{object}" }
        }
        if let dict = value as? [String: Any] {
            var out: [String: Any] = [:]
            for (k, v) in dict {
                // Skip raw base64 screenshots/blobs in on-device text context.
                if k == "image_base64" || k == "screenshot" || k == "png_base64" {
                    out[k] = "[omitted binary image]"
                    continue
                }
                out[k] = prune(
                    v,
                    maxArrayItems: maxArrayItems,
                    maxStringChars: maxStringChars,
                    maxDepth: maxDepth,
                    depth: depth + 1
                )
            }
            return out
        }
        if let arr = value as? [Any] {
            var out: [Any] = arr.prefix(maxArrayItems).map {
                prune(
                    $0,
                    maxArrayItems: maxArrayItems,
                    maxStringChars: maxStringChars,
                    maxDepth: maxDepth,
                    depth: depth + 1
                )
            }
            if arr.count > maxArrayItems {
                out.append("… +\(arr.count - maxArrayItems) more items")
            }
            return out
        }
        if let str = value as? String, str.count > maxStringChars {
            return String(str.prefix(maxStringChars - 1)) + "…"
        }
        return value
    }
}
