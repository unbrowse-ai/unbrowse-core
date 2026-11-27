import Foundation

#if canImport(AppIntents) && canImport(ExtensionFoundation)
import AppIntents
import ExtensionFoundation
import UnbrowseAppleIntelligence

/// Native macOS App Intents Extension (`Unbrowse.app/Contents/PlugIns/UnbrowseIntents.appex`).
/// Hosts all `UnbrowseAppleIntelligence` App Intents (`UnbrowseDoIntent`, `UnbrowseSearchIntent`,
/// `UnbrowseCallIntent`, `UnbrowseAskAppleIntelligenceIntent`, `UnbrowseRouteEntity`, and
/// `UnbrowseShortcuts`) so dragging `Unbrowse.app` from `Unbrowse-macos-arm64.dmg` registers
/// Unbrowse directly in Siri, Spotlight, and Apple Shortcuts.
@available(macOS 14.0, *)
@main
struct UnbrowseIntentsExtension: AppIntentsExtension {}
#else
@main
struct UnbrowseIntentsFallback {
    static func main() {}
}
#endif
