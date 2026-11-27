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

/// Pure, unit-testable layout geometry for anchoring the Unbrowse Dynamic Island HUD
/// into a MacBook Pro / Air camera notch (or top-center pill on external displays).
public struct NotchGeometry: Sendable, Equatable {
    public let hasHardwareNotch: Bool
    public let notchWidth: Double
    public let notchHeight: Double
    public let collapsedFrame: CGRect
    public let expandedFrame: CGRect

    /// Computes collapsed and expanded window frames in macOS screen coordinates (origin bottom-left).
    public static func compute(
        screenFrame: CGRect,
        auxiliaryTopLeft: CGRect?,
        auxiliaryTopRight: CGRect?,
        safeAreaTop: Double,
        wingWidth: Double = 96,
        expandedWidth: Double = 460,
        expandedHeight: Double = 310
    ) -> NotchGeometry {
        let hasNotch: Bool
        let notchW: Double
        let notchH: Double

        if let left = auxiliaryTopLeft,
           let right = auxiliaryTopRight,
           left.width > 0,
           right.width > 0,
           safeAreaTop > 0
        {
            let gap = Double(right.minX - left.maxX)
            if gap > 60 && gap < Double(screenFrame.width) * 0.5 {
                hasNotch = true
                notchW = gap
                notchH = max(safeAreaTop, 32)
            } else {
                hasNotch = false
                notchW = 190
                notchH = 34
            }
        } else {
            hasNotch = false
            notchW = 190
            notchH = 34
        }

        let collapsedW = min(notchW + (wingWidth * 2), Double(screenFrame.width) - 24)
        let collapsedH = hasNotch ? notchH : 34
        let topY = Double(screenFrame.maxY)
        let centerX = Double(screenFrame.midX)

        let collapsed = CGRect(
            x: (centerX - collapsedW / 2.0).rounded(),
            y: (topY - collapsedH).rounded(),
            width: collapsedW.rounded(),
            height: collapsedH.rounded()
        )

        let expW = min(max(expandedWidth, collapsedW), Double(screenFrame.width) - 24)
        let expH = min(expandedHeight, Double(screenFrame.height) - 48)
        let expanded = CGRect(
            x: (centerX - expW / 2.0).rounded(),
            y: (topY - expH).rounded(),
            width: expW.rounded(),
            height: expH.rounded()
        )

        return NotchGeometry(
            hasHardwareNotch: hasNotch,
            notchWidth: notchW,
            notchHeight: notchH,
            collapsedFrame: collapsed,
            expandedFrame: expanded
        )
    }
}
