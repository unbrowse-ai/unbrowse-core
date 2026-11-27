import Foundation

/// Generates and Apple-signs a ready-to-import macOS Apple Shortcut (`Ask Unbrowse.shortcut`)
/// so Mac users can trigger Unbrowse + Apple Intelligence from Siri, Spotlight, Menu Bar,
/// and Share Sheet in one click — even without Xcode installed.
public enum ShortcutInstaller {
    public static let defaultName = "Ask Unbrowse"

    public enum Mode: String, Sendable {
        /// Runs Apple Intelligence on-device (`unbrowse-apple ask --clipboard`), with Services/Quick Actions enabled.
        case onDevice = "on-device"
        /// Fetches clean structured JSON from `unbrowse-apple do --clipboard` and hands it to Shortcuts'
        /// Private Cloud Compute "Use Model" action for pages that exceed the 4,096-token on-device window.
        case privateCloudCompute = "pcc"

        public var defaultShortcutName: String {
            switch self {
            case .onDevice: return "Ask Unbrowse"
            case .privateCloudCompute: return "Ask Unbrowse (Private Cloud Compute)"
            }
        }
    }

    /// Builds an unsigned binary property-list `.shortcut` workflow dictionary.
    public static func buildWorkflowDictionary(
        mode: Mode = .onDevice,
        cliPath: String = "$HOME/.local/bin/unbrowse-apple"
    ) -> [String: Any] {
        let promptUUID = "A1B2C3D4-E5F6-4789-ABCD-100000000001"
        let shellUUID = "A1B2C3D4-E5F6-4789-ABCD-100000000002"
        let pccUUID = "A1B2C3D4-E5F6-4789-ABCD-100000000003"

        let script: String
        switch mode {
        case .onDevice:
            script = """
            export PATH="$HOME/.local/bin:/Applications/Unbrowse.app/Contents/MacOS:/usr/local/bin:/opt/homebrew/bin:$PATH"
            PROMPT="$1"
            if [ -z "$PROMPT" ]; then
              echo "No prompt provided."
              exit 1
            fi
            exec \(cliPath) ask --clipboard "$PROMPT"
            """
        case .privateCloudCompute:
            script = """
            export PATH="$HOME/.local/bin:/Applications/Unbrowse.app/Contents/MacOS:/usr/local/bin:/opt/homebrew/bin:$PATH"
            GOAL="$1"
            if [ -z "$GOAL" ]; then
              echo "No goal provided."
              exit 1
            fi
            exec \(cliPath) do --clipboard --goal "$GOAL"
            """
        }

        let askAction: [String: Any] = [
            "WFWorkflowActionIdentifier": "is.workflow.actions.ask",
            "WFWorkflowActionParameters": [
                "UUID": promptUUID,
                "WFAskActionPrompt": mode == .privateCloudCompute
                    ? "What should Unbrowse fetch for Private Cloud Compute?"
                    : "Ask any website with Unbrowse (Apple Intelligence):",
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

        var actions: [[String: Any]] = [askAction, shellAction]
        let finalOutputUUID: String
        let finalOutputName: String

        if mode == .privateCloudCompute {
            // macOS 26 Shortcuts "Use Model" action configured for Private Cloud Compute
            // so oversized site JSON (>4,096 tokens) summarizes cleanly without overflowing on-device context.
            let pccAction: [String: Any] = [
                "WFWorkflowActionIdentifier": "is.workflow.actions.askllm",
                "WFWorkflowActionParameters": [
                    "UUID": pccUUID,
                    "WFLLMModel": "PrivateCloudCompute",
                    "WFLLMPrompt": [
                        "Value": [
                            "attachmentsByRange": [
                                "{53, 1}": [
                                    "OutputName": "Provided Input",
                                    "OutputUUID": promptUUID,
                                    "Type": "ActionOutput",
                                ],
                                "{76, 1}": [
                                    "OutputName": "Shell Script Result",
                                    "OutputUUID": shellUUID,
                                    "Type": "ActionOutput",
                                ],
                            ],
                            "string": "Answer the user request strictly from the JSON data.\n\u{FFFC}\n\nUnbrowse JSON data:\n\u{FFFC}",
                        ],
                        "WFSerializationType": "WFTextTokenString",
                    ],
                ],
            ]
            actions.append(pccAction)
            finalOutputUUID = pccUUID
            finalOutputName = "Response"
        } else {
            finalOutputUUID = shellUUID
            finalOutputName = "Shell Script Result"
        }

        let showAction: [String: Any] = [
            "WFWorkflowActionIdentifier": "is.workflow.actions.showresult",
            "WFWorkflowActionParameters": [
                "Text": [
                    "Value": [
                        "attachmentsByRange": [
                            "{0, 1}": [
                                "OutputName": finalOutputName,
                                "OutputUUID": finalOutputUUID,
                                "Type": "ActionOutput",
                            ],
                        ],
                        "string": "\u{FFFC}",
                    ],
                    "WFSerializationType": "WFTextTokenString",
                ],
            ],
        ]
        actions.append(showAction)

        return [
            "WFWorkflowClientVersion": "2605.0.5",
            "WFWorkflowMinimumClientVersion": 900,
            "WFWorkflowMinimumClientVersionString": "900",
            "WFWorkflowIcon": [
                "WFWorkflowIconStartColor": 4_282_601_983,
                "WFWorkflowIconGlyphNumber": 59_771,
            ],
            // QuickActions + ActionExtension register the shortcut in Finder / macOS Services right-click menus.
            "WFWorkflowTypes": ["NCWidget", "WatchKit", "MenuBar", "QuickActions", "ActionExtension"],
            "WFWorkflowInputContentItemClasses": ["WFURLContentItem", "WFStringContentItem"],
            "WFWorkflowActions": actions,
        ]
    }

    public static func buildUnsignedWorkflowData(
        mode: Mode = .onDevice,
        cliPath: String = "$HOME/.local/bin/unbrowse-apple"
    ) throws -> Data {
        let dict = buildWorkflowDictionary(mode: mode, cliPath: cliPath)
        return try PropertyListSerialization.data(fromPropertyList: dict, format: .binary, options: 0)
    }

    /// Resolves the final file destination for a shortcut. If `requestedURL` is an existing directory,
    /// writes `<mode.defaultShortcutName>.shortcut` inside it rather than touching the directory itself.
    public static func resolveOutputURL(_ requestedURL: URL, mode: Mode = .onDevice) -> URL {
        var isDir: ObjCBool = false
        if FileManager.default.fileExists(atPath: requestedURL.path, isDirectory: &isDir), isDir.boolValue {
            return requestedURL.appendingPathComponent("\(mode.defaultShortcutName).shortcut")
        }
        return requestedURL
    }

    /// Writes and Apple-signs the `.shortcut` file using macOS's built-in `/usr/bin/shortcuts sign --mode anyone`.
    /// Signs into a temporary file first and only replaces `outputURL` after signing succeeds, so an
    /// existing file or directory is never deleted on failure.
    public static func createSignedShortcut(
        at outputURL: URL,
        mode: Mode = .onDevice,
        cliPath: String = "$HOME/.local/bin/unbrowse-apple"
    ) throws -> URL {
        let finalURL = resolveOutputURL(outputURL, mode: mode)
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("unbrowse-shortcut-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let rawURL = tempDir.appendingPathComponent("raw.shortcut")
        let tempSignedURL = tempDir.appendingPathComponent("signed.shortcut")
        let data = try buildUnsignedWorkflowData(mode: mode, cliPath: cliPath)
        try data.write(to: rawURL, options: .atomic)

        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/bin/shortcuts")
        proc.arguments = ["sign", "--mode", "anyone", "--input", rawURL.path, "--output", tempSignedURL.path]
        let stderrPipe = Pipe()
        proc.standardOutput = Pipe()
        proc.standardError = stderrPipe
        try proc.run()
        proc.waitUntilExit()

        guard proc.terminationStatus == 0, FileManager.default.fileExists(atPath: tempSignedURL.path) else {
            let errText = String(data: stderrPipe.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
            throw UnbrowseError.invalidJSON("`/usr/bin/shortcuts sign` failed (status \(proc.terminationStatus)): \(errText)")
        }

        try FileManager.default.createDirectory(
            at: finalURL.deletingLastPathComponent(),
            withIntermediateDirectories: true
        )
        if FileManager.default.fileExists(atPath: finalURL.path) {
            _ = try FileManager.default.replaceItemAt(finalURL, withItemAt: tempSignedURL)
        } else {
            try FileManager.default.moveItem(at: tempSignedURL, to: finalURL)
        }
        return finalURL
    }

    /// Creates, signs, and opens the shortcut in Apple Shortcuts.app so one click adds it to Siri/Spotlight/Services/Menu Bar.
    @discardableResult
    public static func installAndOpen(
        outputURL: URL? = nil,
        mode: Mode = .onDevice,
        openInApp: Bool = true
    ) throws -> URL {
        let target = outputURL ?? FileManager.default.temporaryDirectory
            .appendingPathComponent("\(mode.defaultShortcutName).shortcut")
        let signed = try createSignedShortcut(at: target, mode: mode)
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
