import Foundation

/// Signed owner client for `POST /owner/{command}` on the local Unbrowse node (`127.0.0.1:7788`).
/// Reads the fresh owner token from `~/.unbrowse/owner.token` (mode 0600) on every request,
/// matching the TypeScript/Python SDKs' `ownerToken` pattern (never caches a stale token across restarts).
public final class UnbrowseOwnerClient: Sendable {
    public let nodeURL: URL
    public let unbrowseHome: URL
    private let explicitToken: String?
    private let verifyReplySignature: Bool

    public init(
        nodeURL: URL? = nil,
        unbrowseHome: URL? = nil,
        token: String? = nil,
        verifyReplySignature: Bool = true
    ) {
        let cfg = UnbrowseConfiguration(nodeURL: nodeURL, token: nil, unbrowseHome: unbrowseHome, verifyReplySignature: verifyReplySignature)
        self.nodeURL = cfg.nodeURL
        self.unbrowseHome = cfg.unbrowseHome
        self.explicitToken = token
        self.verifyReplySignature = verifyReplySignature
    }

    public func resolveOwnerToken() throws -> String {
        if let explicitToken, !explicitToken.isEmpty {
            return explicitToken
        }
        let tokenFile = unbrowseHome.appendingPathComponent("owner.token")
        guard let data = try? Data(contentsOf: tokenFile),
              let raw = String(data: data, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !raw.isEmpty
        else {
            throw UnbrowseError.missingToken(
                "No owner token found at \(tokenFile.path). Start Unbrowse.app or `unbrowse start` first."
            )
        }
        return raw
    }

    public func command(_ name: String, args: [String: Any] = [:]) async throws -> Data {
        let token = try resolveOwnerToken()
        let client = UnbrowseNodeClient(
            configuration: UnbrowseConfiguration(
                nodeURL: nodeURL,
                token: token,
                unbrowseHome: unbrowseHome,
                verifyReplySignature: verifyReplySignature
            )
        )
        let encoded = name.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? name
        return try await client.request(method: "POST", path: "/owner/\(encoded)", body: args)
    }

    public func settings() async throws -> [String: Any] {
        let data = try await command("settings")
        guard let dict = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw UnbrowseError.invalidJSON("Expected settings object from /owner/settings")
        }
        return dict
    }

    @discardableResult
    public func saveSettings(_ settings: [String: Any]) async throws -> Data {
        try await command("save_settings", args: ["settings": settings])
    }

    /// Updates `max_fetch_usdc` inside `/owner/save_settings` (matching `Settings::max_fetch_usdc`).
    @discardableResult
    public func setMaxFetch(usdc: Double) async throws -> Data {
        var current = try await settings()
        current["max_fetch_usdc"] = max(0, usdc)
        return try await saveSettings(current)
    }

    @discardableResult
    public func importSession(host: String) async throws -> Data {
        try await command("import_session", args: ["host": host])
    }

    public func sessions() async throws -> Data {
        try await command("sessions")
    }
}
