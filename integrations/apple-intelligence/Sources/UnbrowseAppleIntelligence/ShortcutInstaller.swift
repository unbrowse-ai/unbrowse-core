import Foundation

/// Generates and Apple-signs a ready-to-import macOS Apple Shortcut (`Ask Unbrowse.shortcut`)
/// so Mac users can trigger Unbrowse + Apple Intelligence from Siri, Spotlight, Menu Bar,
/// and Share Sheet in one click — even without Xcode installed.
public enum ShortcutInstaller {
    public static let defaultName = "Ask Unbrowse"

    /// Builds an unsigned binary property-list `.shortcut` workflow dictionary.
    public static func buildWorkflowDictionary(cliPath: String = "$HOME/.local/bin/unbrowse-apple") -> [String: Any] {
        let promptUUID = "A1B2C3D4-E5F6-4789-ABCD-100000000001"
        let shellUUID = "A1B2C3D4-E5F6-4789-ABCD-100000000002"

        let script = """
        export PATH="$HOME/.local/bin:/Applications/Unbrowse.app/Contents/MacOS:/usr/local/bin:/opt/homebrew/bin:$PATH"
        PROMPT="$1"
        if [ -z "$PROMPT" ]; then
          echo "No prompt provided."
          exit 1
        fi
        exec \(cliPath) ask --clipboard "$PROMPT"
        """

        let askAction: [String: Any] = [
            "WFWorkflowActionIdentifier": "is.workflow.actions.ask",
            "WFWorkflowActionParameters": [
                "UUID": promptUUID,
                "WFAskActionPrompt": "Ask any website with Unbrowse (Apple Intelligence):",
                "WFInputType": "Text",
            ],
        ]

        let shellAction: [String: Any] = [
            "WFWorkflowActionIdentifier": "is.workflow.actions.runshellscript",
            "WFWorkflowActionParameters": [
                "UUID": shellUUID,
                "Shell": "/bin/zsh",
                "InputMode": "as arguments",
                "Script": script,
                "Input": [
                    "Value": [
                        "OutputName": "Provided Input",
                        "OutputUUID": promptUUID,
                        "Type": "ActionOutput",
                    ],
                    "WFSerializationType": "WFTextTokenAttachment",
                ],
            ],
        ]

        let showAction: [String: Any] = [
            "WFWorkflowActionIdentifier": "is.workflow.actions.showresult",
            "WFWorkflowActionParameters": [
                "Text": [
                    "Value": [
                        "attachmentsByRange": [
                            "{0, 1}": [
                                "OutputName": "Shell Script Result",
                                "OutputUUID": shellUUID,
                                "Type": "ActionOutput",
                            ],
                        ],
                        "string": "\u{FFFC}",
                    ],
                    "WFSerializationType": "WFTextTokenString",
                ],
            ],
        ]

        return [
            "WFWorkflowClientVersion": "2605.0.5",
            "WFWorkflowMinimumClientVersion": 900,
            "WFWorkflowMinimumClientVersionString": "900",
            "WFWorkflowIcon": [
                "WFWorkflowIconStartColor": 4_282_601_983,
                "WFWorkflowIconGlyphNumber": 59_771,
            ],
            "WFWorkflowTypes": ["NCWidget", "WatchKit", "MenuBar", "QuickActions"],
            "WFWorkflowInputContentItemClasses": ["WFURLContentItem", "WFStringContentItem"],
            "WFWorkflowActions": [askAction, shellAction, showAction],
        ]
    }

    public static func buildUnsignedWorkflowData(cliPath: String = "$HOME/.local/bin/unbrowse-apple") throws -> Data {
        let dict = buildWorkflowDictionary(cliPath: cliPath)
        return try PropertyListSerialization.data(fromPropertyList: dict, format: .binary, options: 0)
    }

    /// Writes and Apple-signs the `.shortcut` file using macOS's built-in `/usr/bin/shortcuts sign --mode anyone`.
    public static func createSignedShortcut(
        at outputURL: URL,
        cliPath: String = "$HOME/.local/bin/unbrowse-apple"
    ) throws -> URL {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("unbrowse-shortcut-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let rawURL = tempDir.appendingPathComponent("raw.shortcut")
        let data = try buildUnsignedWorkflowData(cliPath: cliPath)
        try data.write(to: rawURL, options: .atomic)

        try FileManager.default.createDirectory(
            at: outputURL.deletingLastPathComponent(),
            withIntermediateDirectories: true
        )
        if FileManager.default.fileExists(atPath: outputURL.path) {
            try FileManager.default.removeItem(at: outputURL)
        }

        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/bin/shortcuts")
        proc.arguments = ["sign", "--mode", "anyone", "--input", rawURL.path, "--output", outputURL.path]
        let stderrPipe = Pipe()
        proc.standardOutput = Pipe()
        proc.standardError = stderrPipe
        try proc.run()
        proc.waitUntilExit()

        guard proc.terminationStatus == 0, FileManager.default.fileExists(atPath: outputURL.path) else {
            let errText = String(data: stderrPipe.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
            throw UnbrowseError.invalidJSON("`/usr/bin/shortcuts sign` failed (status \(proc.terminationStatus)): \(errText)")
        }
        return outputURL
    }

    /// Creates, signs, and opens the shortcut in Apple Shortcuts.app so one click adds it to Siri/Spotlight/Menu Bar.
    @discardableResult
    public static func installAndOpen(
        outputURL: URL? = nil,
        openInApp: Bool = true
    ) throws -> URL {
        let target = outputURL ?? FileManager.default.temporaryDirectory
            .appendingPathComponent("\(defaultName).shortcut")
        let signed = try createSignedShortcut(at: target)
        if openInApp {
            let openProc = Process()
            openProc.executableURL = URL(fileURLWithPath: "/usr/bin/open")
            openProc.arguments = [signed.path]
            try openProc.run()
            openProc.waitUntilExit()
        }
        return signed
    }
}
