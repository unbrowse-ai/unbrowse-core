import Foundation

#if canImport(AppIntents)
import AppIntents

/// Native macOS App Entity representing a learned or network Unbrowse route.
/// Exposed to Siri, Spotlight, and Shortcuts pickers.
@available(macOS 14.0, *)
public struct UnbrowseRouteEntity: AppEntity, Sendable {
    public static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Unbrowse Route")
    public static let defaultQuery = UnbrowseRouteEntityQuery()

    public var id: String
    public var site: String
    public var title: String
    public var routeDescription: String
    public var method: String
    public var path: String

    public var displayRepresentation: DisplayRepresentation {
        let subtitleText: String
        if path.isEmpty {
            subtitleText = site.isEmpty ? "Network route" : "\(site) (network route)"
        } else {
            subtitleText = "\(method) \(site)\(path)"
        }
        return DisplayRepresentation(
            title: "\(title)",
            subtitle: "\(subtitleText)"
        )
    }

    public init(summary: UnbrowseRouteSummary) {
        self.id = summary.id
        self.site = summary.site
        self.title = summary.title
        self.routeDescription = summary.description
        self.method = summary.method
        self.path = summary.path
    }
}

@available(macOS 14.0, *)
public struct UnbrowseRouteEntityQuery: EntityStringQuery {
    public init() {}

    public func entities(for identifiers: [String]) async throws -> [UnbrowseRouteEntity] {
        try await Self.resolveEntities(for: identifiers, using: UnbrowseNodeClient())
    }

    public static func resolveEntities(
        for identifiers: [String],
        using client: UnbrowseNodeClient
    ) async throws -> [UnbrowseRouteEntity] {
        let local = (try? await client.searchRoutes(query: "")) ?? []
        var byID = Dictionary(uniqueKeysWithValues: local.map { ($0.id, UnbrowseRouteEntity(summary: $0)) })
        var resolved: [UnbrowseRouteEntity] = []
        for rawID in identifiers {
            let id = rawID.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !id.isEmpty else { continue }
            if let hit = byID[id] {
                resolved.append(hit)
                continue
            }
            // Fall back to search by id or route inspect so saved routes with metadata resolve cleanly.
            if let searched = try? await client.searchRoutes(query: id),
               let match = searched.first(where: { $0.id == id })
            {
                let entity = UnbrowseRouteEntity(summary: match)
                byID[id] = entity
                resolved.append(entity)
                continue
            }
            if let data = try? await client.inspectRoute(id: id),
               let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
            {
                let site = (obj["site"] as? String) ?? ""
                let desc = (obj["what"] as? String) ?? (obj["description"] as? String) ?? id
                let method = (obj["method"] as? String) ?? "GET"
                let path = (obj["path"] as? String) ?? ""
                let summary = UnbrowseRouteSummary(
                    id: id,
                    site: site,
                    title: site.isEmpty ? desc : "\(site): \(desc)",
                    description: desc,
                    method: method,
                    path: path,
                    remote: true
                )
                let entity = UnbrowseRouteEntity(summary: summary)
                byID[id] = entity
                resolved.append(entity)
                continue
            }
            // An unfetched network route saved in a Shortcut is keyed by its entry ID and is neither
            // stored locally nor indexed by ID in search/inspect. Preserve its ID as a placeholder
            // entity so Shortcuts still reaches UnbrowseCallIntent.perform() and fetches it on call.
            let label = id.count > 16 ? "\(id.prefix(12))…" : id
            let fallback = UnbrowseRouteSummary(
                id: id,
                site: "network",
                title: "Unbrowse Route \(label)",
                description: "Network route \(id)",
                method: "POST",
                path: "",
                remote: true
            )
            let entity = UnbrowseRouteEntity(summary: fallback)
            byID[id] = entity
            resolved.append(entity)
        }
        return resolved
    }

    public func entities(matching string: String) async throws -> [UnbrowseRouteEntity] {
        let client = UnbrowseNodeClient()
        let routes = try await client.searchRoutes(query: string)
        return routes.map(UnbrowseRouteEntity.init(summary:))
    }

    public func suggestedEntities() async throws -> [UnbrowseRouteEntity] {
        let client = UnbrowseNodeClient()
        let routes = try await client.searchRoutes(query: "")
        return Array(routes.prefix(12)).map(UnbrowseRouteEntity.init(summary:))
    }
}

/// App Intent: Run an Unbrowse goal against a website (`unbrowse_do`).
/// Chainable in Shortcuts with macOS 26's "Use Model" Apple Intelligence action.
@available(macOS 14.0, *)
public struct UnbrowseDoIntent: AppIntent {
    public static let title: LocalizedStringResource = "Ask Website with Unbrowse"
    public static let description = IntentDescription(
        "Fetch live structured data from a website through your local Unbrowse node over plain HTTP.",
        categoryName: "Web"
    )
    public static let openAppWhenRun: Bool = false

    @Parameter(title: "Goal", description: "What you want from the website in plain words.")
    public var goal: String

    @Parameter(title: "Website URL", description: "Optional https:// URL of a page that performs the goal.")
    public var url: URL?

    public init() {}

    public init(goal: String, url: URL? = nil) {
        self.goal = goal
        self.url = url
    }

    public static var parameterSummary: some ParameterSummary {
        Summary("Ask \(\.$goal) on \(\.$url)")
    }

    public func perform() async throws -> some IntentResult & ReturnsValue<String> & ProvidesDialog {
        let client = UnbrowseNodeClient()
        let data = try await client.doGoal(goal: goal, url: url?.absoluteString)
        let output = String(data: data, encoding: .utf8) ?? ""
        let summary = ResponseCompactor.compactJSON(data, maxChars: 600)
        return .result(value: output, dialog: IntentDialog(stringLiteral: summary))
    }
}

/// App Intent: Search learned and network Unbrowse routes (`unbrowse_search`).
@available(macOS 14.0, *)
public struct UnbrowseSearchIntent: AppIntent {
    public static let title: LocalizedStringResource = "Search Unbrowse Routes"
    public static let description = IntentDescription(
        "Find learned website routes on this Mac and the Unbrowse network.",
        categoryName: "Web"
    )
    public static let openAppWhenRun: Bool = false

    @Parameter(title: "Query", description: "Site or task to search for.", default: "")
    public var query: String

    public init() {}

    public init(query: String) {
        self.query = query
    }

    public func perform() async throws -> some IntentResult & ReturnsValue<[UnbrowseRouteEntity]> & ProvidesDialog {
        let client = UnbrowseNodeClient()
        let routes = try await client.searchRoutes(query: query)
        let entities = routes.map(UnbrowseRouteEntity.init(summary:))
        let dialogText: String
        if entities.isEmpty {
            dialogText = query.isEmpty ? "No Unbrowse routes found yet." : "No Unbrowse routes matched '\(query)'."
        } else {
            let preview = entities.prefix(5).map(\.title).joined(separator: "\n")
            dialogText = "Found \(entities.count) Unbrowse routes:\n\(preview)"
        }
        return .result(value: entities, dialog: IntentDialog(stringLiteral: dialogText))
    }
}

/// App Intent: Call a learned Unbrowse route by id (`unbrowse_call`).
@available(macOS 14.0, *)
public struct UnbrowseCallIntent: AppIntent {
    public static let title: LocalizedStringResource = "Run Unbrowse Route"
    public static let description = IntentDescription(
        "Call a learned Unbrowse route directly over HTTP with optional JSON inputs.",
        categoryName: "Web"
    )
    public static let openAppWhenRun: Bool = false

    @Parameter(title: "Route", description: "The learned Unbrowse route to run.")
    public var route: UnbrowseRouteEntity

    @Parameter(title: "Inputs JSON", description: "Optional JSON object of route inputs, e.g. {\"q\":\"rust\"}.")
    public var inputsJSON: String?

    @Parameter(title: "Require Touch ID", description: "Prompt with Touch ID before executing this route.", default: false)
    public var requireTouchID: Bool

    public init() {}

    public init(route: UnbrowseRouteEntity, inputsJSON: String? = nil, requireTouchID: Bool = false) {
        self.route = route
        self.inputsJSON = inputsJSON
        self.requireTouchID = requireTouchID
    }

    public static var parameterSummary: some ParameterSummary {
        Summary("Run \(\.$route) with \(\.$inputsJSON)")
    }

    public func perform() async throws -> some IntentResult & ReturnsValue<String> & ProvidesDialog {
        let inputs = try parseJSONObject(inputsJSON)
        let client = UnbrowseNodeClient()
        let isWrite = await client.routeIsWrite(id: route.id)
        if requireTouchID || isWrite {
            try await MacBiometricGate.authorize(reason: "Approve Unbrowse route '\(route.title)'")
        }
        let data = try await client.callRoute(id: route.id, inputs: inputs)
        let output = String(data: data, encoding: .utf8) ?? ""
        let summary = ResponseCompactor.compactJSON(data, maxChars: 600)
        return .result(value: output, dialog: IntentDialog(stringLiteral: summary))
    }
}

@available(macOS 15.0, *)
extension UnbrowseRouteEntity: IndexedEntity {}

/// App Intent: Ask Unbrowse in Type to Siri (⌘ ⌘), Siri voice, or Shortcuts.
/// Uses Apple Intelligence's on-device Foundation Model on macOS 26+, falling back to direct
/// `unbrowse_do` over plain HTTP on macOS 14–15.
@available(macOS 14.0, *)
public struct UnbrowseAskAppleIntelligenceIntent: AppIntent {
    public static let title: LocalizedStringResource = "Ask Unbrowse"
    public static let description = IntentDescription(
        "Use macOS's on-device Apple Intelligence model with Unbrowse tools to answer a question from live websites.",
        categoryName: "Intelligence"
    )
    public static let openAppWhenRun: Bool = false

    @Parameter(title: "Prompt", description: "Question or task for Unbrowse.")
    public var prompt: String

    @Parameter(title: "Website URL", description: "Optional starting URL for Unbrowse.")
    public var url: URL?

    public init() {}

    public init(prompt: String, url: URL? = nil) {
        self.prompt = prompt
        self.url = url
    }

    public static var parameterSummary: some ParameterSummary {
        Summary("Ask \(\.$prompt) on \(\.$url)")
    }

    public func perform() async throws -> some IntentResult & ReturnsValue<String> & ProvidesDialog {
        #if canImport(FoundationModels)
        if #available(macOS 26.0, *), UnbrowseAppleIntelligenceAgent.availability().isAvailable {
            let agent = UnbrowseAppleIntelligenceAgent()
            let answer = try await agent.ask(prompt, url: url?.absoluteString)
            return .result(value: answer, dialog: IntentDialog(stringLiteral: answer))
        }
        #endif
        let client = UnbrowseNodeClient()
        let data = try await client.doGoal(goal: prompt, url: url?.absoluteString)
        let summary = ResponseCompactor.compactJSON(data, maxChars: 600)
        return .result(value: summary, dialog: IntentDialog(stringLiteral: summary))
    }
}

/// Built-in Type to Siri (⌘ ⌘), Siri voice, and Spotlight phrases for Unbrowse.
/// Apple requires every AppShortcut phrase to include `\(.applicationName)` ("Unbrowse").
@available(macOS 14.0, *)
public struct UnbrowseShortcuts: AppShortcutsProvider {
    public static var appShortcuts: [AppShortcut] {
        AppShortcut(
            intent: UnbrowseAskAppleIntelligenceIntent(),
            phrases: [
                "Ask \(.applicationName)",
                "Use \(.applicationName)",
                "Check the web with \(.applicationName)",
            ],
            shortTitle: "Ask Unbrowse",
            systemImageName: "sparkles"
        )
        AppShortcut(
            intent: UnbrowseDoIntent(),
            phrases: [
                "Ask a website with \(.applicationName)",
                "Fetch website data with \(.applicationName)",
            ],
            shortTitle: "Ask Website",
            systemImageName: "globe"
        )
        AppShortcut(
            intent: UnbrowseSearchIntent(),
            phrases: [
                "Search routes in \(.applicationName)",
                "List \(.applicationName) routes",
                "Show \(.applicationName) routes",
            ],
            shortTitle: "Search Routes",
            systemImageName: "magnifyingglass"
        )
        AppShortcut(
            intent: UnbrowseCallIntent(),
            phrases: [
                "Run a route with \(.applicationName)",
                "Run \(\.$route) in \(.applicationName)",
            ],
            shortTitle: "Run Route",
            systemImageName: "bolt.fill"
        )
    }
}
#endif
