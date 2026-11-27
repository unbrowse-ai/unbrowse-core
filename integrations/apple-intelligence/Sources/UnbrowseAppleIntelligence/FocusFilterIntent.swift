import Foundation

#if canImport(AppIntents)
import AppIntents

/// Helper that applies a Focus filter's settings and restores the pre-Focus baseline when Focus ends.
public enum UnbrowseFocusStateStore {
    private static let managedKeys = ["paused", "share_routes", "max_fetch_usdc"]

    public static func baselineURL(in unbrowseHome: URL) -> URL {
        unbrowseHome.appendingPathComponent("focus-baseline.json")
    }

    public static func apply(
        owner: UnbrowseOwnerClient,
        pauseNode: Bool,
        keepPrivate: Bool,
        maxFetchUsdc: Double?
    ) async throws {
        let baselineFile = baselineURL(in: owner.unbrowseHome)
        let hasOverrides = pauseNode || keepPrivate || maxFetchUsdc != nil

        let existingBaseline: [String: Any]? = {
            guard let data = try? Data(contentsOf: baselineFile),
                  let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
            else {
                return nil
            }
            return obj
        }()

        if !hasOverrides {
            // Focus turned off (or switched to a filter with no overrides): restore pre-Focus settings.
            guard let baseline = existingBaseline else {
                return
            }
            var current = try await owner.settings()
            for key in managedKeys {
                if let value = baseline[key] {
                    current[key] = value
                }
            }
            _ = try await owner.saveSettings(current)
            try? FileManager.default.removeItem(at: baselineFile)
            return
        }

        var current = try await owner.settings()
        let baseline: [String: Any]
        if let existingBaseline {
            baseline = existingBaseline
        } else {
            var snapshot: [String: Any] = [:]
            for key in managedKeys {
                if let value = current[key] {
                    snapshot[key] = value
                }
            }
            if let data = try? JSONSerialization.data(withJSONObject: snapshot, options: [.sortedKeys]) {
                try? FileManager.default.createDirectory(at: owner.unbrowseHome, withIntermediateDirectories: true)
                try? data.write(to: baselineFile, options: .atomic)
            }
            baseline = snapshot
        }

        // Start from baseline for all managed keys so switching between Focus modes undoes unset toggles.
        for key in managedKeys {
            if let value = baseline[key] {
                current[key] = value
            }
        }
        if pauseNode {
            current["paused"] = true
        }
        if keepPrivate {
            current["share_routes"] = "off"
        }
        if let cap = maxFetchUsdc {
            current["max_fetch_usdc"] = max(0, cap)
        }
        _ = try await owner.saveSettings(current)
    }
}

/// Native macOS Focus Filter (`SetFocusFilterIntent`) for Unbrowse.
/// Lets macOS Focus modes (Work, Personal, Do Not Disturb) automatically pause route sharing
/// or tighten the node's per-fetch USDC spend cap while that Focus is active, and restores
/// the previous node settings when that Focus ends.
@available(macOS 14.0, *)
public struct UnbrowseFocusFilter: SetFocusFilterIntent {
    public static let title: LocalizedStringResource = "Set Unbrowse Focus Mode"
    public static let description: IntentDescription? = IntentDescription(
        "Automatically pause Unbrowse route sharing or adjust your max route fee while a macOS Focus is active."
    )

    @Parameter(title: "Pause node while Focus is on", default: false)
    public var pauseNode: Bool

    @Parameter(title: "Keep routes private (stop sharing)", default: false)
    public var keepPrivate: Bool

    @Parameter(title: "Max route fetch fee (USDC)", description: "Optional per-route USDC ceiling during this Focus (0 = free/local only).")
    public var maxFetchUsdc: Double?

    public init() {}

    public var displayRepresentation: DisplayRepresentation {
        var parts: [String] = []
        if pauseNode { parts.append("Pause node") }
        if keepPrivate { parts.append("Sharing off") }
        if let cap = maxFetchUsdc { parts.append(String(format: "Max $%.2f", cap)) }
        let subtitle = parts.isEmpty ? "Default Unbrowse settings" : parts.joined(separator: " · ")
        return DisplayRepresentation(title: "Unbrowse Focus", subtitle: "\(subtitle)")
    }

    public func perform() async throws -> some IntentResult {
        try await UnbrowseFocusStateStore.apply(
            owner: UnbrowseOwnerClient(),
            pauseNode: pauseNode,
            keepPrivate: keepPrivate,
            maxFetchUsdc: maxFetchUsdc
        )
        return .result()
    }
}
#endif
