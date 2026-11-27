import Foundation

#if canImport(AppIntents)
import AppIntents

/// Native macOS Focus Filter (`SetFocusFilterIntent`) for Unbrowse.
/// Lets macOS Focus modes (Work, Personal, Do Not Disturb) automatically pause route sharing
/// or tighten the node's per-fetch USDC spend cap while that Focus is active.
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
        let owner = UnbrowseOwnerClient()
        if let cap = maxFetchUsdc {
            _ = try await owner.setMaxFetch(usdc: max(0, cap))
        }
        if pauseNode || keepPrivate {
            var current = try await owner.settings()
            if pauseNode {
                current["paused"] = true
            }
            if keepPrivate {
                current["share_routes"] = "off"
            }
            _ = try await owner.saveSettings(current)
        }
        return .result()
    }
}
#endif
