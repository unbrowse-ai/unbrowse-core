import Foundation

#if canImport(FoundationModels)
import FoundationModels

/// Native Apple Intelligence (`FoundationModels.Tool`) wrappers for the local Unbrowse node.
///
/// Uses `DynamicGenerationSchema` + `GeneratedContent` so the package compiles cleanly with both
/// Xcode and standalone Swift Command Line Tools (no compiler macro plugin dependency), while
/// giving Apple's on-device Foundation Model typed tool schemas for every Unbrowse call.
@available(macOS 26.0, *)
public enum UnbrowseTools {
    /// The core read/call toolset sized to leave ample headroom inside Apple Intelligence's
    /// on-device 4,096-token context window.
    public static func all(
        client: UnbrowseNodeClient = UnbrowseNodeClient(),
        defaultURL: String? = nil
    ) -> [any Tool] {
        [
            UnbrowseDoTool(client: client, defaultURL: defaultURL),
            UnbrowseSearchTool(client: client),
            UnbrowseCallTool(client: client),
            UnbrowseInspectTool(client: client),
            UnbrowseOpenTool(client: client),
            UnbrowseLoginsTool(client: client),
            UnbrowseWhoamiTool(client: client),
        ]
    }
}

@available(macOS 26.0, *)
private func makeObjectSchema(
    name: String,
    description: String,
    properties: [DynamicGenerationSchema.Property]
) -> GenerationSchema {
    let root = DynamicGenerationSchema(name: name, description: description, properties: properties)
    return try! GenerationSchema(root: root, dependencies: [])
}

@available(macOS 26.0, *)
private func stringProp(_ name: String, description: String, optional: Bool = false) -> DynamicGenerationSchema.Property {
    DynamicGenerationSchema.Property(
        name: name,
        description: description,
        schema: DynamicGenerationSchema(type: String.self),
        isOptional: optional
    )
}

@available(macOS 26.0, *)
public struct UnbrowseDoTool: Tool {
    public typealias Arguments = GeneratedContent
    public typealias Output = String

    public let name = "unbrowse_do"
    public let description = "Fetch live JSON data from a website for a goal. Calls a learned route directly over HTTP, or learns one from url."
    public let parameters: GenerationSchema = makeObjectSchema(
        name: "UnbrowseDoArguments",
        description: "Goal and optional URL for unbrowse_do.",
        properties: [
            stringProp("goal", description: "What data or action you want from the website, in plain words."),
            stringProp("url", description: "Optional full https:// URL of a page that performs the goal.", optional: true),
            stringProp("ask", description: "Optional ask ID from a still_working reply to collect its finished answer.", optional: true),
        ]
    )

    private let client: UnbrowseNodeClient
    private let defaultURL: String?
    private let maxChars: Int

    public init(
        client: UnbrowseNodeClient = UnbrowseNodeClient(),
        defaultURL: String? = nil,
        maxChars: Int = ResponseCompactor.defaultMaxChars
    ) {
        self.client = client
        self.defaultURL = defaultURL
        self.maxChars = maxChars
    }

    public func call(arguments: GeneratedContent) async throws -> String {
        let goal = (try? arguments.value(String.self, forProperty: "goal")) ?? ""
        let modelURL = (try? arguments.value(String?.self, forProperty: "url")) ?? nil
        let ask = (try? arguments.value(String?.self, forProperty: "ask")) ?? nil
        let effectiveURL = (modelURL?.isEmpty == false) ? modelURL : defaultURL
        return try await runToolCall(maxChars: maxChars) {
            try await client.doGoal(goal: goal, url: effectiveURL, ask: ask)
        }
    }
}

@available(macOS 26.0, *)
public struct UnbrowseSearchTool: Tool {
    public typealias Arguments = GeneratedContent
    public typealias Output = String

    public let name = "unbrowse_search"
    public let description = "List or search learned and network Unbrowse routes on the local node. Pass an empty query \"\" to list all available routes."
    public let parameters: GenerationSchema = makeObjectSchema(
        name: "UnbrowseSearchArguments",
        description: "Optional search query for unbrowse_search.",
        properties: [
            stringProp("query", description: "Optional search query naming the site or task (e.g. 'hacker news'). Leave empty to list all routes.", optional: true),
        ]
    )

    private let client: UnbrowseNodeClient
    private let maxChars: Int

    public init(client: UnbrowseNodeClient = UnbrowseNodeClient(), maxChars: Int = ResponseCompactor.defaultMaxChars) {
        self.client = client
        self.maxChars = maxChars
    }

    public func call(arguments: GeneratedContent) async throws -> String {
        let query = ((try? arguments.value(String?.self, forProperty: "query")) ?? nil) ?? ""
        return try await runToolCall(maxChars: maxChars) {
            try await client.search(query: query)
        }
    }
}

@available(macOS 26.0, *)
public struct UnbrowseCallTool: Tool {
    public typealias Arguments = GeneratedContent
    public typealias Output = String

    public let name = "unbrowse_call"
    public let description = "Call a known Unbrowse route by its exact id with optional JSON inputs."
    public let parameters: GenerationSchema = makeObjectSchema(
        name: "UnbrowseCallArguments",
        description: "Route id and optional JSON inputs for unbrowse_call.",
        properties: [
            stringProp("routeId", description: "The exact route id returned by unbrowse_search or unbrowse_do."),
            stringProp("inputsJSON", description: "Optional JSON object of route input parameters, e.g. '{\"q\":\"swift\"}'.", optional: true),
        ]
    )

    private let client: UnbrowseNodeClient
    private let maxChars: Int

    public init(client: UnbrowseNodeClient = UnbrowseNodeClient(), maxChars: Int = ResponseCompactor.defaultMaxChars) {
        self.client = client
        self.maxChars = maxChars
    }

    public func call(arguments: GeneratedContent) async throws -> String {
        let routeId = try arguments.value(String.self, forProperty: "routeId")
        let inputsJSON = (try? arguments.value(String?.self, forProperty: "inputsJSON")) ?? nil
        return try await runToolCall(maxChars: maxChars) {
            let inputs = try parseJSONObject(inputsJSON)
            return try await client.callRoute(id: routeId, inputs: inputs)
        }
    }
}

@available(macOS 26.0, *)
public struct UnbrowseInspectTool: Tool {
    public typealias Arguments = GeneratedContent
    public typealias Output = String

    public let name = "unbrowse_inspect"
    public let description = "Inspect one specific route's inputs and steps by its exact route id (call unbrowse_search first to list routes)."
    public let parameters: GenerationSchema = makeObjectSchema(
        name: "UnbrowseInspectArguments",
        description: "Route id for unbrowse_inspect.",
        properties: [
            stringProp("routeId", description: "The exact route id from unbrowse_search to inspect."),
        ]
    )

    private let client: UnbrowseNodeClient
    private let maxChars: Int

    public init(client: UnbrowseNodeClient = UnbrowseNodeClient(), maxChars: Int = ResponseCompactor.defaultMaxChars) {
        self.client = client
        self.maxChars = maxChars
    }

    public func call(arguments: GeneratedContent) async throws -> String {
        let routeId = try arguments.value(String.self, forProperty: "routeId")
        return try await runToolCall(maxChars: maxChars) {
            try await client.inspectRoute(id: routeId)
        }
    }
}

@available(macOS 26.0, *)
public struct UnbrowseOpenTool: Tool {
    public typealias Arguments = GeneratedContent
    public typealias Output = String

    public let name = "unbrowse_open"
    public let description = "Preview an unbrowse:// link (site routes or a single entry) without calling or paying."
    public let parameters: GenerationSchema = makeObjectSchema(
        name: "UnbrowseOpenArguments",
        description: "Link or site query for unbrowse_open.",
        properties: [
            stringProp("query", description: "An unbrowse:// link or site name, e.g. 'unbrowse://news.ycombinator.com'."),
        ]
    )

    private let client: UnbrowseNodeClient
    private let maxChars: Int

    public init(client: UnbrowseNodeClient = UnbrowseNodeClient(), maxChars: Int = ResponseCompactor.defaultMaxChars) {
        self.client = client
        self.maxChars = maxChars
    }

    public func call(arguments: GeneratedContent) async throws -> String {
        let query = try arguments.value(String.self, forProperty: "query")
        return try await runToolCall(maxChars: maxChars) {
            try await client.openLink(query: query)
        }
    }
}

@available(macOS 26.0, *)
public struct UnbrowseLoginsTool: Tool {
    public typealias Arguments = GeneratedContent
    public typealias Output = String

    public let name = "unbrowse_logins"
    public let description = "List saved vault logins and cards by reference only (never passwords or numbers)."
    public let parameters: GenerationSchema = makeObjectSchema(
        name: "UnbrowseLoginsArguments",
        description: "Optional site filter for unbrowse_logins.",
        properties: [
            stringProp("site", description: "Optional site filter; leave empty to list all references.", optional: true),
        ]
    )

    private let client: UnbrowseNodeClient
    private let maxChars: Int

    public init(client: UnbrowseNodeClient = UnbrowseNodeClient(), maxChars: Int = ResponseCompactor.defaultMaxChars) {
        self.client = client
        self.maxChars = maxChars
    }

    public func call(arguments: GeneratedContent) async throws -> String {
        return try await runToolCall(maxChars: maxChars) {
            try await client.logins()
        }
    }
}

@available(macOS 26.0, *)
public struct UnbrowseWhoamiTool: Tool {
    public typealias Arguments = GeneratedContent
    public typealias Output = String

    public let name = "unbrowse_whoami"
    public let description = "Return this agent key's name, node address, and browser status."
    public let parameters: GenerationSchema = makeObjectSchema(
        name: "UnbrowseWhoamiArguments",
        description: "No required arguments.",
        properties: []
    )

    private let client: UnbrowseNodeClient
    private let maxChars: Int

    public init(client: UnbrowseNodeClient = UnbrowseNodeClient(), maxChars: Int = ResponseCompactor.defaultMaxChars) {
        self.client = client
        self.maxChars = maxChars
    }

    public func call(arguments: GeneratedContent) async throws -> String {
        return try await runToolCall(maxChars: maxChars) {
            try await client.whoami()
        }
    }
}

/// Availability status of Apple's on-device Foundation Model.
public enum AppleIntelligenceStatus: Sendable, Equatable {
    case available
    case deviceNotEligible
    case appleIntelligenceNotEnabled
    case modelNotReady
    case unavailable(String)

    public var isAvailable: Bool {
        if case .available = self { return true }
        return false
    }

    public var summary: String {
        switch self {
        case .available:
            return "available"
        case .deviceNotEligible:
            return "device not eligible (requires Apple Silicon Mac)"
        case .appleIntelligenceNotEnabled:
            return "Apple Intelligence is turned off in System Settings > Apple Intelligence & Siri"
        case .modelNotReady:
            return "on-device Apple Intelligence model is still downloading or preparing"
        case .unavailable(let reason):
            return reason
        }
    }
}

/// On-device Apple Intelligence agent backed by `SystemLanguageModel.default` and Unbrowse tools.
@available(macOS 26.0, *)
public final class UnbrowseAppleIntelligenceAgent: Sendable {
    public static let defaultInstructions = """
        You are an on-device macOS assistant connected to the user's local Unbrowse node.
        Always call an Unbrowse tool before answering questions about websites or routes.
        Prefer unbrowse_do when you know the goal (and pass url when given).
        Use unbrowse_search to discover already-learned routes and unbrowse_call to invoke a known route id.
        Never invent titles, numbers, links, or facts: quote only values explicitly returned by the tool, and if a requested field is absent from the tool output, say so plainly.
        """

    private let client: UnbrowseNodeClient
    private let instructions: String

    public init(
        client: UnbrowseNodeClient = UnbrowseNodeClient(),
        instructions: String = defaultInstructions
    ) {
        self.client = client
        self.instructions = instructions
    }

    public static func availability() -> AppleIntelligenceStatus {
        switch SystemLanguageModel.default.availability {
        case .available:
            return .available
        case .unavailable(.deviceNotEligible):
            return .deviceNotEligible
        case .unavailable(.appleIntelligenceNotEnabled):
            return .appleIntelligenceNotEnabled
        case .unavailable(.modelNotReady):
            return .modelNotReady
        case .unavailable(let other):
            return .unavailable(String(describing: other))
        }
    }

    public func ask(_ prompt: String, url: String? = nil) async throws -> String {
        let status = Self.availability()
        guard status.isAvailable else {
            throw UnbrowseError.appleIntelligenceUnavailable(status.summary)
        }
        let session = LanguageModelSession(
            model: .default,
            tools: UnbrowseTools.all(client: client, defaultURL: url),
            instructions: instructions
        )
        let fullPrompt: String
        if let url, !url.isEmpty {
            fullPrompt = "\(prompt)\n\nTarget URL: \(url)"
        } else {
            fullPrompt = prompt
        }
        let response = try await session.respond(to: fullPrompt)
        return response.content
    }
}
#endif

private func runToolCall(maxChars: Int, _ body: () async throws -> Data) async throws -> String {
    do {
        let data = try await body()
        return ResponseCompactor.compactJSON(data, maxChars: maxChars)
    } catch let UnbrowseError.httpError(status, message) where (400...499).contains(status) {
        let errObj: [String: Any] = ["ok": false, "status": status, "error": message]
        if let data = try? JSONSerialization.data(withJSONObject: errObj, options: [.sortedKeys]),
           let text = String(data: data, encoding: .utf8)
        {
            return text
        }
        return "{\"ok\":false,\"status\":\(status)}"
    } catch let UnbrowseError.invalidJSON(message) {
        let errObj: [String: Any] = ["ok": false, "error": message]
        if let data = try? JSONSerialization.data(withJSONObject: errObj, options: [.sortedKeys]),
           let text = String(data: data, encoding: .utf8)
        {
            return text
        }
        return "{\"ok\":false,\"error\":\"invalid JSON\"}"
    }
}

internal func parseJSONObject(_ raw: String?) throws -> [String: Any] {
    guard let raw = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else {
        return [:]
    }
    guard let data = raw.data(using: .utf8),
          let parsed = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
    else {
        throw UnbrowseError.invalidJSON("Expected a JSON object for route inputs, got: \(raw)")
    }
    return parsed
}
