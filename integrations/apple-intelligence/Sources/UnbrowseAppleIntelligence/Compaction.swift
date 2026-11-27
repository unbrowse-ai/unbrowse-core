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
            if text.count <= maxChars {
                return text
            }
            if let dict = tighter as? [String: Any],
               let bounded = fitDictionaryPreservingEnvelope(dict, maxChars: maxChars)
            {
                return bounded
            }
            return truncate(text, maxChars: maxChars)
        }
        return truncate(String(data: data, encoding: .utf8) ?? "", maxChars: maxChars)
    }

    /// When a response object still exceeds `maxChars`, reserve space for top-level safety and status
    /// keys (`possible_commit`, `retry`, `ok`, `error`, `how`, `route_id`, `outcome`, `ask`) so
    /// sorted-key truncation of `data` can never clip off write-safety warnings.
    private static func fitDictionaryPreservingEnvelope(_ dict: [String: Any], maxChars: Int) -> String? {
        guard dict["data"] != nil else { return nil }
        let priorityKeys = ["ok", "error", "possible_commit", "retry", "how", "route_id", "outcome", "ask"]
        var shell: [String: Any] = [:]
        for key in priorityKeys {
            if let val = dict[key], !(val is NSNull) {
                shell[key] = val
            }
        }
        guard !shell.isEmpty else { return nil }

        let dataText: String
        if let rawData = dict["data"],
           JSONSerialization.isValidJSONObject(rawData),
           let serialized = try? JSONSerialization.data(withJSONObject: rawData, options: [.sortedKeys]),
           let str = String(data: serialized, encoding: .utf8)
        {
            dataText = str
        } else if let str = dict["data"] as? String {
            dataText = str
        } else {
            dataText = "\(dict["data"] ?? "")"
        }

        var probe = shell
        probe["data"] = ""
        guard let probeBytes = try? JSONSerialization.data(withJSONObject: probe, options: [.sortedKeys]),
              let probeStr = String(data: probeBytes, encoding: .utf8)
        else {
            return nil
        }

        // Account for JSON escaping overhead conservatively when slicing `data` into the remaining budget.
        let remaining = maxChars - probeStr.count
        if remaining > 48 {
            var candidateBudget = remaining
            for _ in 0..<4 {
                shell["data"] = truncate(dataText, maxChars: candidateBudget)
                if let out = try? JSONSerialization.data(withJSONObject: shell, options: [.sortedKeys]),
                   let str = String(data: out, encoding: .utf8)
                {
                    if str.count <= maxChars {
                        return str
                    }
                    let excess = str.count - maxChars
                    candidateBudget = max(0, candidateBudget - excess - 8)
                    if candidateBudget <= 40 { break }
                } else {
                    break
                }
            }
        }

        shell["data"] = "[truncated]"
        if let out = try? JSONSerialization.data(withJSONObject: shell, options: [.sortedKeys]),
           let str = String(data: out, encoding: .utf8),
           str.count <= maxChars
        {
            return str
        }
        shell.removeValue(forKey: "data")
        if let out = try? JSONSerialization.data(withJSONObject: shell, options: [.sortedKeys]),
           let str = String(data: out, encoding: .utf8)
        {
            return str
        }
        return nil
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
