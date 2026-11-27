import Foundation
#if canImport(AppKit)
import AppKit
#endif

/// Native macOS clipboard helpers (`NSPasteboard.general`).
public enum MacClipboard {
    public static func readString() -> String? {
        #if canImport(AppKit)
        return NSPasteboard.general.string(forType: .string)
        #else
        return nil
        #endif
    }

    /// Returns the clipboard string if it is a valid `http://` or `https://` URL.
    public static func readHTTPURL() -> String? {
        guard let raw = readString()?.trimmingCharacters(in: .whitespacesAndNewlines),
              !raw.isEmpty,
              let url = URL(string: raw),
              let scheme = url.scheme?.lowercased(),
              scheme == "http" || scheme == "https",
              url.host != nil
        else {
            return nil
        }
        return raw
    }

    @discardableResult
    public static func writeString(_ text: String) -> Bool {
        #if canImport(AppKit)
        let pb = NSPasteboard.general
        pb.clearContents()
        return pb.setString(text, forType: .string)
        #else
        return false
        #endif
    }
}

/// Sends a native macOS Notification Center banner without shell interpolation.
public enum MacNotifier {
    @discardableResult
    public static func notify(title: String, body: String) -> Bool {
        let trimmedBody = String(body.replacingOccurrences(of: "\n", with: " ").prefix(200))
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/osascript")
        // Pass title and body via argv (`on run argv`) so arbitrary quotes/backslashes never inject AppleScript.
        process.arguments = [
            "-e", "on run argv",
            "-e", "display notification (item 2 of argv) with title (item 1 of argv)",
            "-e", "end run",
            title,
            trimmedBody,
        ]
        process.standardOutput = Pipe()
        process.standardError = Pipe()
        do {
            try process.run()
            process.waitUntilExit()
            return process.terminationStatus == 0
        } catch {
            return false
        }
    }
}
