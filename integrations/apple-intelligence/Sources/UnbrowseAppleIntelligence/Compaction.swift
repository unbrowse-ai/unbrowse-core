import Foundation

/// Shapes Unbrowse JSON responses so they fit cleanly inside Apple Intelligence's
/// on-device Foundation Model context window (4,096 tokens) without dropping the data
/// that matters most.
public enum ResponseCompactor {
    /// Conservative character budget per tool call (~900 tokens) so a multi-step
    /// on-device session still has room for instructions, schema, prompt, and reply.
    public static let defaultMaxChars = 3_600

    /// Envelope fields the local node returns alongside `data` that waste tokens in a 4K on-device window.
    /// Never strip `possible_commit`, `retry`, or `also_sends`: they warn the model about write side effects.
    private static let lowSignalEnvelopeKeys: Set<String> = [
        "fields", "outcome_from", "paid_unb", "paid_usdc",
        "truncated", "browser", "ask", "ms", "inputs_schema",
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

    /// When a response object still exceeds `maxChars`, reserve space for top-level write-safety and
    /// status keys (`possible_commit`, `retry`, `ok`, `how`, `route_id`, `outcome`, `ask`) first,
    /// then fit `error` and `data` into whatever budget remains so write-safety warnings are never clipped.
    private static func fitDictionaryPreservingEnvelope(_ dict: [String: Any], maxChars: Int) -> String? {
        let fixedKeys = ["possible_commit", "retry", "also_sends", "ok", "how", "route_id", "outcome", "ask"]
        var shell: [String: Any] = [:]
        for key in fixedKeys {
            if let val = dict[key], !(val is NSNull) {
                shell[key] = val
            }
        }
        guard !shell.isEmpty else { return nil }

        // Helper to serialize `obj` with sorted keys.
        func encode(_ obj: [String: Any]) -> String? {
            guard let bytes = try? JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys]),
                  let str = String(data: bytes, encoding: .utf8)
            else { return nil }
            return str
        }

        // Helper to fit a variable-length string field into `shell` within `maxChars`.
        func insertBoundedString(_ rawText: String, forKey key: String) {
            var probe = shell
            probe[key] = ""
            guard let probeStr = encode(probe) else { return }
            let remaining = maxChars - probeStr.count
            guard remaining > 4 else { return }

            if rawText.count <= remaining {
                var candidate = shell
                candidate[key] = rawText
                if let encoded = encode(candidate), encoded.count <= maxChars {
                    shell = candidate
                    return
                }
            }

            var budget = remaining
            for _ in 0..<5 {
                let piece: String
                if budget > 40 {
                    piece = truncate(rawText, maxChars: budget)
                } else {
                    piece = String(rawText.prefix(max(1, budget - 1))) + "…"
                }
                var candidate = shell
                candidate[key] = piece
                if let encoded = encode(candidate) {
                    if encoded.count <= maxChars {
                        shell = candidate
                        return
                    }
                    let excess = encoded.count - maxChars
                    budget = max(0, budget - excess - 4)
                    if budget <= 1 { break }
                } else {
                    break
                }
            }
        }

        // Preserve `error` ahead of `data` when both are present, truncating `error` if needed.
        if let errVal = dict["error"], !(errVal is NSNull) {
            let errText: String
            if let s = errVal as? String {
                errText = s
            } else if JSONSerialization.isValidJSONObject(errVal),
                      let bytes = try? JSONSerialization.data(withJSONObject: errVal, options: [.sortedKeys]),
                      let s = String(data: bytes, encoding: .utf8)
            {
                errText = s
            } else {
                errText = "\(errVal)"
            }
            insertBoundedString(errText, forKey: "error")
        }

        if let rawData = dict["data"], !(rawData is NSNull) {
            let dataText: String
            if JSONSerialization.isValidJSONObject(rawData),
               let serialized = try? JSONSerialization.data(withJSONObject: rawData, options: [.sortedKeys]),
               let str = String(data: serialized, encoding: .utf8)
            {
                dataText = str
            } else if let str = rawData as? String {
                dataText = str
            } else {
                dataText = "\(rawData)"
            }
            insertBoundedString(dataText, forKey: "data")
        }

        if let out = encode(shell), out.count <= maxChars {
            return out
        }
        // Last resort: drop optional non-safety keys (`how`, `route_id`, `outcome`, `ask`) so
        // `possible_commit`, `retry`, and `ok` still fit even in very tiny budgets.
        for dropKey in ["data", "error", "ask", "outcome", "route_id", "how"] {
            shell.removeValue(forKey: dropKey)
            if let out = encode(shell), out.count <= maxChars {
                return out
            }
        }
        return encode(shell)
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
            let routeDict = dict["route"] as? [String: Any]
            if let alsoSends = result["also_sends"] ?? dict["also_sends"] ?? routeDict?["also_sends"], !(alsoSends is NSNull) {
                slim["also_sends"] = alsoSends
            }
            if !slim.isEmpty { return slim }
        }
        if dict["data"] != nil || dict["possible_commit"] != nil || dict["retry"] != nil || dict["also_sends"] != nil {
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
