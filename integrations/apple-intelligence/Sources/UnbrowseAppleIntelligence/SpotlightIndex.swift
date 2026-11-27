import Foundation
#if canImport(CoreSpotlight)
import CoreSpotlight
#endif
#if canImport(UniformTypeIdentifiers)
import UniformTypeIdentifiers
#endif

/// Indexes learned Unbrowse routes into macOS CoreSpotlight (`Cmd+Space` Spotlight search)
/// under domain `network.unbrowse.routes`.
public enum MacSpotlightIndexer {
    public static let domainIdentifier = "network.unbrowse.routes"

    public struct IndexItemDescriptor: Sendable, Equatable {
        public let uniqueIdentifier: String
        public let domainIdentifier: String
        public let title: String
        public let contentDescription: String
        public let keywords: [String]
        public let deepLink: String
    }

    /// Pure descriptor builder (unit-testable without touching the system Spotlight daemon).
    public static func descriptors(for routes: [UnbrowseRouteSummary]) -> [IndexItemDescriptor] {
        routes.map { route in
            let link = route.site.isEmpty ? "unbrowse://route/\(route.id)" : "unbrowse://\(route.site)/\(route.id)"
            let subtitle = route.path.isEmpty
                ? "\(route.site) (Unbrowse route)"
                : "\(route.method) \(route.site)\(route.path)"
            var keywords = ["unbrowse", "route", route.id]
            if !route.site.isEmpty { keywords.append(route.site) }
            keywords.append(contentsOf: route.description.split(separator: " ").prefix(8).map(String.init))
            return IndexItemDescriptor(
                uniqueIdentifier: link,
                domainIdentifier: domainIdentifier,
                title: route.title,
                contentDescription: "\(route.description) — \(subtitle)",
                keywords: keywords,
                deepLink: link
            )
        }
    }

    /// Indexes routes into macOS Spotlight when running in a Spotlight-capable context.
    @discardableResult
    public static func index(routes: [UnbrowseRouteSummary]) async throws -> Int {
        #if canImport(CoreSpotlight) && canImport(UniformTypeIdentifiers)
        guard CSSearchableIndex.isIndexingAvailable() else {
            throw UnbrowseError.invalidJSON("CoreSpotlight indexing is unavailable in this process.")
        }
        let items = descriptors(for: routes).map { desc -> CSSearchableItem in
            let attrs = CSSearchableItemAttributeSet(contentType: .url)
            attrs.title = desc.title
            attrs.contentDescription = desc.contentDescription
            attrs.keywords = desc.keywords
            attrs.url = URL(string: desc.deepLink)
            return CSSearchableItem(
                uniqueIdentifier: desc.uniqueIdentifier,
                domainIdentifier: desc.domainIdentifier,
                attributeSet: attrs
            )
        }
        try await CSSearchableIndex.default().indexSearchableItems(items)
        return items.count
        #else
        throw UnbrowseError.invalidJSON("CoreSpotlight unavailable on this platform.")
        #endif
    }

    /// Clears all Unbrowse routes previously indexed into Spotlight.
    public static func clear() async throws {
        #if canImport(CoreSpotlight)
        guard CSSearchableIndex.isIndexingAvailable() else { return }
        try await CSSearchableIndex.default().deleteSearchableItems(withDomainIdentifiers: [domainIdentifier])
        #endif
    }
}
