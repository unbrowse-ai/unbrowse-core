import Foundation

public enum UnbrowseError: Error, LocalizedError, Sendable {
    case invalidURL(String)
    case missingToken(String)
    case nodeUnreachable(String)
    case redirectRefused(String)
    case invalidReplySignature
    case httpError(status: Int, message: String)
    case invalidJSON(String)
    case appleIntelligenceUnavailable(String)

    public var errorDescription: String? {
        switch self {
        case .invalidURL(let url):
            return "Invalid Unbrowse URL: \(url)"
        case .missingToken(let hint):
            return "No Unbrowse agent token found. \(hint)"
        case .nodeUnreachable(let detail):
            return "Could not reach the Unbrowse node: \(detail)"
        case .redirectRefused(let location):
            return "Refused HTTP redirect from Unbrowse node (\(location)): signed requests never follow redirects."
        case .invalidReplySignature:
            return "The Unbrowse node reply signature (x-unbrowse-reply) did not match."
        case .httpError(let status, let message):
            return "Unbrowse node answered HTTP \(status): \(message)"
        case .invalidJSON(let detail):
            return "Invalid JSON: \(detail)"
        case .appleIntelligenceUnavailable(let reason):
            return "Apple Intelligence is not available on this Mac: \(reason)"
        }
    }
}

/// A summary of a learned or network route returned by `unbrowse_search`.
public struct UnbrowseRouteSummary: Sendable, Equatable, Codable {
    public let id: String
    public let site: String
    public let title: String
    public let description: String
    public let method: String
    public let path: String
    public let remote: Bool

    public init(
        id: String,
        site: String,
        title: String,
        description: String,
        method: String = "GET",
        path: String = "",
        remote: Bool = false
    ) {
        self.id = id
        self.site = site
        self.title = title
        self.description = description
        self.method = method
        self.path = path
        self.remote = remote
    }
}

/// Configuration for connecting to the local Unbrowse node.
public struct UnbrowseConfiguration: Sendable {
    public static let defaultNodeURL = URL(string: "http://127.0.0.1:7788")!

    public let nodeURL: URL
    public let token: String?
    public let unbrowseHome: URL
    /// Explicit agent index, or `nil` to resolve the node's first agent via `~/.unbrowse/bridges/first` (falling back to 0).
    public let agentIndex: Int?
    public let verifyReplySignature: Bool

    public init(
        nodeURL: URL? = nil,
        token: String? = nil,
        unbrowseHome: URL? = nil,
        agentIndex: Int? = nil,
        verifyReplySignature: Bool = true
    ) {
        let env = ProcessInfo.processInfo.environment
        if let nodeURL {
            self.nodeURL = nodeURL
        } else if let raw = env["UNBROWSE_NODE"]?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !raw.isEmpty,
                  let parsed = URL(string: raw)
        {
            self.nodeURL = parsed
        } else {
            self.nodeURL = Self.defaultNodeURL
        }

        if let token, !token.isEmpty {
            self.token = token
        } else if let envToken = env["UNBROWSE_AGENT_TOKEN"]?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !envToken.isEmpty
        {
            self.token = envToken
        } else {
            self.token = nil
        }

        if let unbrowseHome {
            self.unbrowseHome = unbrowseHome
        } else if let rawHome = env["UNBROWSE_HOME"]?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !rawHome.isEmpty
        {
            self.unbrowseHome = URL(fileURLWithPath: rawHome)
        } else {
            self.unbrowseHome = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".unbrowse")
        }

        self.agentIndex = agentIndex
        self.verifyReplySignature = verifyReplySignature
    }

    /// Resolves the agent token from explicit config, `UNBROWSE_AGENT_TOKEN`, or the owner's grant file
    /// (`~/.unbrowse/bridges/first` → `agent-<first>.token`, else `agent-0.token`, matching `unb mcp --agent first`).
    public func resolveToken() throws -> String {
        if let token, !token.isEmpty {
            return token
        }
        let bridges = unbrowseHome.appendingPathComponent("bridges")
        var candidateIndices: [Int] = []
        if let explicit = agentIndex {
            candidateIndices.append(explicit)
        } else {
            let firstFile = bridges.appendingPathComponent("first")
            if let data = try? Data(contentsOf: firstFile),
               let raw = String(data: data, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines),
               let firstIdx = Int(raw)
            {
                candidateIndices.append(firstIdx)
            }
            if !candidateIndices.contains(0) {
                candidateIndices.append(0)
            }
        }

        for idx in candidateIndices {
            let grant = bridges.appendingPathComponent("agent-\(idx).token")
            if let data = try? Data(contentsOf: grant),
               let raw = String(data: data, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !raw.isEmpty
            {
                return raw
            }
        }
        throw UnbrowseError.missingToken(
            "Open Unbrowse.app (or run `unbrowse connect`) to write the agent grant, or set UNBROWSE_AGENT_TOKEN."
        )
    }
}

/// Refuses HTTP redirects so a signed request for `127.0.0.1:7788` is never forwarded elsewhere.
private final class NoRedirectDelegate: NSObject, URLSessionTaskDelegate, Sendable {
    func urlSession(
        _ session: URLSession,
        task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest,
        completionHandler: @escaping (URLRequest?) -> Void
    ) {
        completionHandler(nil)
    }
}

/// Signed HTTP client for the local Unbrowse node (`http://127.0.0.1:7788`).
public final class UnbrowseNodeClient: Sendable {
    public let configuration: UnbrowseConfiguration
    private let session: URLSession
    private let noRedirectDelegate = NoRedirectDelegate()

    public init(configuration: UnbrowseConfiguration = UnbrowseConfiguration()) {
        self.configuration = configuration
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = 120
        config.timeoutIntervalForResource = 360
        self.session = URLSession(configuration: config, delegate: noRedirectDelegate, delegateQueue: nil)
    }

    /// Runs `POST /v1/do` (`unbrowse_do`).
    /// When `waitMs` is nil and the node answers `still_working` (slow first-time learn > 45 s or profile contention),
    /// automatically collects the finished result using the returned `ask` ID with backoff on rapid replies until
    /// completion or `maxCollectWait`.
    public func doGoal(
        goal: String,
        url: String? = nil,
        inputs: [String: Any]? = nil,
        waitMs: Int? = nil,
        ask: String? = nil,
        maxCollectWait: TimeInterval = 300,
        initialBackoff: TimeInterval = 0.5,
        maxBackoff: TimeInterval = 2.0
    ) async throws -> Data {
        var payload: [String: Any] = [:]
        if let ask, !ask.isEmpty {
            payload["ask"] = ask
        } else {
            payload["goal"] = goal
            if let url, !url.isEmpty {
                payload["url"] = url
            }
            if let inputs, !inputs.isEmpty {
                payload["inputs"] = inputs
            }
        }
        if let waitMs {
            payload["wait_ms"] = waitMs
        }
        let firstStarted = Date()
        var response = try await request(method: "POST", path: "/v1/do", body: payload)
        guard waitMs == nil else {
            return response
        }

        let deadline = Date().addingTimeInterval(maxCollectWait)
        var lastElapsed = Date().timeIntervalSince(firstStarted)
        var backoff = max(0.01, initialBackoff)
        while Date() < deadline, let pendingAsk = Self.pendingAskID(in: response) {
            // If the node answered immediately (e.g., browser profile contention hurry signal),
            // back off before polling again so we never flood the local node.
            if lastElapsed < 1.0 {
                let remaining = deadline.timeIntervalSinceNow
                if remaining <= 0 { break }
                let delay = min(backoff, remaining)
                try await Task.sleep(nanoseconds: UInt64(delay * 1_000_000_000))
                backoff = min(backoff * 2.0, maxBackoff)
            } else {
                backoff = max(0.01, initialBackoff)
            }
            let started = Date()
            response = try await request(method: "POST", path: "/v1/do", body: ["ask": pendingAsk])
            lastElapsed = Date().timeIntervalSince(started)
        }
        return response
    }

    private static func pendingAskID(in data: Data) -> String? {
        guard let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return nil
        }
        let outcome = obj["outcome"] as? String
        let how = obj["how"] as? String
        guard outcome == "still_working" || how == "working" else {
            return nil
        }
        guard let ask = obj["ask"] as? String, !ask.isEmpty else {
            return nil
        }
        return ask
    }

    /// Runs `GET /v1/routes?q=` (`unbrowse_search`).
    public func search(query: String) async throws -> Data {
        let items = query.isEmpty ? [] : [URLQueryItem(name: "q", value: query)]
        return try await request(method: "GET", path: "/v1/routes", queryItems: items)
    }

    /// Parses `GET /v1/routes` output into typed route summaries for App Intents / Spotlight.
    public func searchRoutes(query: String) async throws -> [UnbrowseRouteSummary] {
        let data = try await search(query: query)
        return Self.parseRouteSummaries(from: data)
    }

    /// Runs `POST /v1/routes/{id}/call` (`unbrowse_call`).
    public func callRoute(id: String, inputs: [String: Any] = [:]) async throws -> Data {
        let encoded = id.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? id
        let payload: [String: Any] = ["inputs": inputs]
        return try await request(method: "POST", path: "/v1/routes/\(encoded)/call", body: payload)
    }

    /// Runs `GET /v1/open?q=` (`unbrowse_open`).
    public func openLink(query: String) async throws -> Data {
        try await request(method: "GET", path: "/v1/open", queryItems: [URLQueryItem(name: "q", value: query)])
    }

    /// Runs `GET /v1/routes/{id}/inspect` (`unbrowse_inspect`).
    public func inspectRoute(id: String) async throws -> Data {
        let encoded = id.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? id
        return try await request(method: "GET", path: "/v1/routes/\(encoded)/inspect")
    }

    /// Returns true if `id` is a write route (checking `/v1/routes` listing where the node
    /// exposes `"write": true`, as well as `/v1/routes/{id}/inspect` for `write` or `also_sends`).
    public func routeIsWrite(id: String) async -> Bool {
        if let data = try? await search(query: ""),
           let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let list = obj["routes"] as? [[String: Any]]
        {
            for item in list {
                let candidate = (item["id"] as? String) ?? (item["route_id"] as? String)
                if candidate == id, (item["write"] as? Bool) == true {
                    return true
                }
            }
        }
        guard let data = try? await inspectRoute(id: id),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else {
            return false
        }
        if (obj["write"] as? Bool) == true { return true }
        if let route = obj["route"] as? [String: Any], (route["write"] as? Bool) == true { return true }
        if let alsoSends = obj["also_sends"] as? [Any], !alsoSends.isEmpty { return true }
        return false
    }

    /// Runs `GET /v1/logins` (`unbrowse_logins`).
    public func logins() async throws -> Data {
        try await request(method: "GET", path: "/v1/logins")
    }

    /// Runs `GET /v1/whoami` (`unbrowse_whoami`).
    public func whoami() async throws -> Data {
        try await request(method: "GET", path: "/v1/whoami")
    }

    /// Runs `POST /v1/walk` (`unbrowse_walk`).
    public func walk(url: String, goal: String? = nil) async throws -> Data {
        var payload: [String: Any] = ["url": url]
        if let goal, !goal.isEmpty {
            payload["goal"] = goal
        }
        return try await request(method: "POST", path: "/v1/walk", body: payload)
    }

    /// Runs `POST /v1/routes/{id}/judge` (`unbrowse_judge`).
    public func judgeRoute(id: String, verdict: String, why: String? = nil, url: String? = nil) async throws -> Data {
        let encoded = id.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? id
        var payload: [String: Any] = ["verdict": verdict]
        if let why, !why.isEmpty { payload["why"] = why }
        if let url, !url.isEmpty { payload["url"] = url }
        return try await request(method: "POST", path: "/v1/routes/\(encoded)/judge", body: payload)
    }

    /// Low-level signed request against the node.
    public func request(
        method: String,
        path: String,
        queryItems: [URLQueryItem] = [],
        body: [String: Any]? = nil
    ) async throws -> Data {
        let token = try configuration.resolveToken()
        guard var components = URLComponents(url: configuration.nodeURL, resolvingAgainstBaseURL: true) else {
            throw UnbrowseError.invalidURL(configuration.nodeURL.absoluteString)
        }
        let basePath = components.path == "/" ? "" : components.path
        components.path = basePath + (path.hasPrefix("/") ? path : "/\(path)")
        if !queryItems.isEmpty {
            // Percent-encode literal `+` as `%2B` so form-style query decoders (Axum Query) don't turn `C++` into `C  `.
            var allowed = CharacterSet.urlQueryAllowed
            allowed.remove(charactersIn: "+&=?")
            components.percentEncodedQuery = queryItems.map { item in
                let k = item.name.addingPercentEncoding(withAllowedCharacters: allowed) ?? item.name
                let v = (item.value ?? "").addingPercentEncoding(withAllowedCharacters: allowed) ?? (item.value ?? "")
                return "\(k)=\(v)"
            }.joined(separator: "&")
        }
        guard let url = components.url else {
            throw UnbrowseError.invalidURL("\(configuration.nodeURL.absoluteString)\(path)")
        }

        let bodyData: Data
        if let body {
            bodyData = try JSONSerialization.data(withJSONObject: body, options: [.sortedKeys])
        } else {
            bodyData = Data()
        }

        let (signedHeaders, nonce) = try UnbrowseSigner.signedHeaders(
            token: token,
            method: method,
            url: url,
            body: bodyData
        )

        var req = URLRequest(url: url)
        req.httpMethod = method.uppercased()
        req.httpBody = body == nil ? nil : bodyData
        if body != nil {
            req.setValue("application/json", forHTTPHeaderField: "content-type")
        }
        req.setValue("application/json", forHTTPHeaderField: "accept")
        for (k, v) in signedHeaders {
            req.setValue(v, forHTTPHeaderField: k)
        }

        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: req)
        } catch {
            throw UnbrowseError.nodeUnreachable("\(configuration.nodeURL.absoluteString): \(error.localizedDescription)")
        }

        guard let http = response as? HTTPURLResponse else {
            throw UnbrowseError.nodeUnreachable("Non-HTTP response from \(url.absoluteString)")
        }

        if (300...399).contains(http.statusCode) {
            let loc = http.value(forHTTPHeaderField: "location") ?? "unknown"
            throw UnbrowseError.redirectRefused(loc)
        }

        if configuration.verifyReplySignature {
            let replySig = http.value(forHTTPHeaderField: UnbrowseSigner.replyHeader)
            guard UnbrowseSigner.verifyReply(
                token: token,
                status: http.statusCode,
                replySignature: replySig,
                body: data,
                nonce: nonce
            ) else {
                throw UnbrowseError.invalidReplySignature
            }
        }

        guard (200...299).contains(http.statusCode) else {
            let message = Self.extractErrorMessage(from: data) ?? HTTPURLResponse.localizedString(forStatusCode: http.statusCode)
            throw UnbrowseError.httpError(status: http.statusCode, message: message)
        }

        return data
    }

    public static func parseRouteSummaries(from data: Data) -> [UnbrowseRouteSummary] {
        guard let root = try? JSONSerialization.jsonObject(with: data) else { return [] }
        let items: [[String: Any]]
        if let dict = root as? [String: Any], let arr = dict["routes"] as? [[String: Any]] {
            items = arr
        } else if let dict = root as? [String: Any], let arr = dict["results"] as? [[String: Any]] {
            items = arr
        } else if let arr = root as? [[String: Any]] {
            items = arr
        } else {
            return []
        }

        return items.compactMap { item in
            guard let id = item["id"] as? String ?? item["route_id"] as? String else { return nil }
            let listed = item["listed_as"] as? [String: Any]
            let remote = (item["remote"] as? Bool) ?? (listed != nil)
            let site = (item["site"] as? String)
                ?? (item["domain"] as? String)
                ?? (listed?["site"] as? String)
                ?? ""
            let what = (item["what"] as? String)
                ?? (item["description"] as? String)
                ?? (listed?["what"] as? String)
                ?? (item["name"] as? String)
                ?? id
            let method = (item["method"] as? String) ?? (remote ? "NETWORK" : "GET")
            let path = (item["path"] as? String) ?? ""
            let title = site.isEmpty ? what : "\(site): \(what)"
            return UnbrowseRouteSummary(
                id: id,
                site: site,
                title: title,
                description: what,
                method: method,
                path: path,
                remote: remote
            )
        }
    }

    private static func extractErrorMessage(from data: Data) -> String? {
        if let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let err = obj["error"] as? String,
           !err.isEmpty
        {
            return err
        }
        let text = String(data: data, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines)
        return (text?.isEmpty == false) ? text : nil
    }
}

/// Checks whether a 200 OK JSON body from the local Unbrowse node represents a failed call or goal
/// (e.g. `ok: false` or a non-null `error`, either at top level or inside `result`).
/// Matches `unb`'s failure check (`unbrowse-node/app/src/bin/unb.rs`: `"error": null` is not a failure).
public enum UnbrowseResponseStatus {
    public static func indicatesFailure(_ data: Data) -> Bool {
        guard let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return false
        }
        if let ok = obj["ok"] as? Bool, !ok {
            return true
        }
        if let err = obj["error"], !(err is NSNull) {
            return true
        }
        if let result = obj["result"] as? [String: Any] {
            if let ok = result["ok"] as? Bool, !ok {
                return true
            }
            if let err = result["error"], !(err is NSNull) {
                return true
            }
        }
        return false
    }
}
