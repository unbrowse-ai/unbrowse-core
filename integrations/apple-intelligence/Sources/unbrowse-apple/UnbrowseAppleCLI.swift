import Foundation
import UnbrowseAppleIntelligence

@main
struct UnbrowseAppleCLI {
    static func main() async {
        let args = Array(CommandLine.arguments.dropFirst())
        guard let command = args.first else {
            printUsage()
            exit(0)
        }

        do {
            switch command {
            case "-h", "--help", "help":
                printUsage()
            case "status":
                let jsonMode = args.contains("--json")
                try await runStatus(jsonMode: jsonMode)
            case "tools":
                let jsonMode = args.contains("--json")
                runTools(jsonMode: jsonMode)
            case "ask":
                try await runAsk(Array(args.dropFirst()))
            case "do":
                try await runDo(Array(args.dropFirst()))
            case "search":
                try await runSearch(Array(args.dropFirst()))
            case "call":
                try await runCall(Array(args.dropFirst()))
            case "notch":
                await runNotch()
            case "shortcut":
                try runShortcut(Array(args.dropFirst()))
            default:
                fputs("unbrowse-apple: unknown command '\(command)'\n\n", stderr)
                printUsage()
                exit(2)
            }
        } catch {
            fputs("error: \(error.localizedDescription)\n", stderr)
            exit(1)
        }
    }

    private static func printUsage() {
        print("""
        unbrowse-apple — Apple Intelligence native CLI for Unbrowse on Mac

        Usage:
          unbrowse-apple status [--json]
              Check Apple Intelligence availability and local Unbrowse node status.

          unbrowse-apple ask "<prompt>" [--url <https://...>] [--clipboard] [--copy] [--notify] [--json]
              Run macOS's on-device Apple Intelligence model with Unbrowse tools.
              --clipboard attaches a URL (or text) from the macOS clipboard; --copy copies the answer.
              Requires Apple Silicon and macOS 26+ with Apple Intelligence enabled.

          unbrowse-apple notch
              Launch the native MacBook Notch Dynamic Island HUD and Menu Bar companion.

          unbrowse-apple shortcut [--out <path>] [--no-open]
              Generate, Apple-sign, and open "Ask Unbrowse.shortcut" in Apple Shortcuts
              for 1-click Siri, Spotlight, and Menu Bar setup.

          unbrowse-apple do --goal "<goal>" [--url <https://...>] [--clipboard] [--copy] [--notify]
              Call POST /v1/do on the local Unbrowse node with signed headers.

          unbrowse-apple search "<query>"
              Search learned and network Unbrowse routes (GET /v1/routes).

          unbrowse-apple call <route-id> [--inputs '<json>']
              Call a learned route by id (POST /v1/routes/<id>/call).

          unbrowse-apple tools [--json]
              List the node primitives registered with Apple Intelligence.

        Environment:
          UNBROWSE_NODE          Node URL (default: http://127.0.0.1:7788)
          UNBROWSE_AGENT_TOKEN   Agent token (optional; defaults to ~/.unbrowse/bridges/agent-0.token)
          UNBROWSE_HOME          Node data directory (default: ~/.unbrowse)
        """)
    }

    private static func runStatus(jsonMode: Bool) async throws {
        let osVersion = ProcessInfo.processInfo.operatingSystemVersionString
        let compiledWithFM: Bool
        let aiAvailable: Bool
        let aiSummary: String

        #if canImport(FoundationModels)
        compiledWithFM = true
        if #available(macOS 26.0, *) {
            let status = UnbrowseAppleIntelligenceAgent.availability()
            aiAvailable = status.isAvailable
            aiSummary = status.summary
        } else {
            aiAvailable = false
            aiSummary = "requires macOS 26.0 or later for on-device FoundationModels"
        }
        #else
        compiledWithFM = false
        aiAvailable = false
        aiSummary = "built without FoundationModels SDK (requires macOS 26 SDK)"
        #endif

        let client = UnbrowseNodeClient()
        let nodeOK: Bool
        let nodeSummary: String
        do {
            let data = try await client.whoami()
            nodeOK = true
            nodeSummary = ResponseCompactor.compactJSON(data, maxChars: 400)
        } catch {
            nodeOK = false
            nodeSummary = error.localizedDescription
        }

        if jsonMode {
            let payload: [String: Any] = [
                "macos": osVersion,
                "apple_intelligence": [
                    "compiled_with_foundation_models": compiledWithFM,
                    "available": aiAvailable,
                    "status": aiSummary,
                ],
                "node": [
                    "url": client.configuration.nodeURL.absoluteString,
                    "reachable": nodeOK,
                    "detail": nodeSummary,
                ],
                "tools": UnbrowseGeneratedTools.all.count,
            ]
            let data = try JSONSerialization.data(withJSONObject: payload, options: [.prettyPrinted, .sortedKeys])
            print(String(data: data, encoding: .utf8) ?? "{}")
        } else {
            print("macOS:              \(osVersion)")
            print("Apple Intelligence: \(aiAvailable ? "available" : "unavailable") (\(aiSummary))")
            print("Unbrowse node:      \(client.configuration.nodeURL.absoluteString) (\(nodeOK ? "connected" : "unreachable"))")
            if !nodeOK {
                print("  note: \(nodeSummary)")
            }
            print("Node tools:         \(UnbrowseGeneratedTools.all.count) primitives")
        }
    }

    private static func runTools(jsonMode: Bool) {
        if jsonMode {
            let list = UnbrowseGeneratedTools.all.map { t in
                ["name": t.name, "method": t.method, "path": t.path, "description": t.description]
            }
            if let data = try? JSONSerialization.data(withJSONObject: list, options: [.prettyPrinted, .sortedKeys]),
               let text = String(data: data, encoding: .utf8)
            {
                print(text)
            }
            return
        }
        for tool in UnbrowseGeneratedTools.all {
            print("\(tool.name)  [\(tool.method) \(tool.path)]")
            print("  \(tool.description)")
        }
    }

    private static func runAsk(_ args: [String]) async throws {
        var promptParts: [String] = []
        var url: String?
        var jsonMode = false
        var useClipboard = false
        var copyResult = false
        var notifyResult = false
        var i = 0
        while i < args.count {
            switch args[i] {
            case "--url":
                i += 1
                guard i < args.count else { throw UnbrowseError.invalidURL("missing value after --url") }
                url = args[i]
            case "--json":
                jsonMode = true
            case "--clipboard":
                useClipboard = true
            case "--copy":
                copyResult = true
            case "--notify":
                notifyResult = true
            default:
                promptParts.append(args[i])
            }
            i += 1
        }
        var prompt = promptParts.joined(separator: " ").trimmingCharacters(in: .whitespacesAndNewlines)
        if useClipboard {
            if url == nil, let clipURL = MacClipboard.readHTTPURL() {
                url = clipURL
            } else if let clipText = MacClipboard.readString()?.trimmingCharacters(in: .whitespacesAndNewlines),
                      !clipText.isEmpty,
                      !prompt.contains(clipText)
            {
                let snippet = String(clipText.prefix(1200))
                prompt = prompt.isEmpty ? snippet : "\(prompt)\n\nClipboard context:\n\(snippet)"
            }
        }
        guard !prompt.isEmpty else {
            throw UnbrowseError.invalidJSON("Usage: unbrowse-apple ask \"<prompt>\" [--url <https://...>] [--clipboard] [--copy] [--notify]")
        }

        #if canImport(FoundationModels)
        if #available(macOS 26.0, *) {
            let agent = UnbrowseAppleIntelligenceAgent()
            let answer = try await agent.ask(prompt, url: url)
            if copyResult {
                MacClipboard.writeString(answer)
            }
            if notifyResult {
                MacNotifier.notify(title: "Unbrowse · Apple Intelligence", body: answer)
            }
            if jsonMode {
                let payload: [String: Any] = ["ok": true, "model": "apple-intelligence-on-device", "answer": answer]
                let data = try JSONSerialization.data(withJSONObject: payload, options: [.prettyPrinted, .sortedKeys])
                print(String(data: data, encoding: .utf8) ?? "{}")
            } else {
                print(answer)
            }
            return
        }
        #endif
        throw UnbrowseError.appleIntelligenceUnavailable("requires macOS 26.0+ with Apple Intelligence enabled")
    }

    private static func runNotch() async {
        #if canImport(AppKit) && canImport(SwiftUI)
        if #available(macOS 14.0, *) {
            await MainActor.run {
                NotchHUDController.launch()
            }
            return
        }
        #endif
        fputs("unbrowse-apple notch requires macOS 14.0+ with AppKit and SwiftUI\n", stderr)
        exit(1)
    }

    private static func runShortcut(_ args: [String]) throws {
        var outPath: String?
        var openInApp = true
        var i = 0
        while i < args.count {
            switch args[i] {
            case "--out":
                i += 1
                guard i < args.count else { throw UnbrowseError.invalidJSON("missing path after --out") }
                outPath = args[i]
            case "--no-open":
                openInApp = false
            default:
                outPath = args[i]
            }
            i += 1
        }
        let targetURL = outPath.map { URL(fileURLWithPath: $0) }
        let signed = try ShortcutInstaller.installAndOpen(outputURL: targetURL, openInApp: openInApp)
        if openInApp {
            print("Signed and opened Apple Shortcut: \(signed.path)")
            print("Click \"Add Shortcut\" in Shortcuts to enable Siri, Spotlight, and Menu Bar access.")
        } else {
            print("Signed Apple Shortcut: \(signed.path)")
        }
    }

    private static func runDo(_ args: [String]) async throws {
        var goal: String?
        var url: String?
        var useClipboard = false
        var copyResult = false
        var notifyResult = false
        var positional: [String] = []
        var i = 0
        while i < args.count {
            switch args[i] {
            case "--goal":
                i += 1
                if i < args.count { goal = args[i] }
            case "--url":
                i += 1
                if i < args.count { url = args[i] }
            case "--clipboard":
                useClipboard = true
            case "--copy":
                copyResult = true
            case "--notify":
                notifyResult = true
            default:
                positional.append(args[i])
            }
            i += 1
        }
        if useClipboard && url == nil {
            url = MacClipboard.readHTTPURL()
        }
        let finalGoal = (goal ?? positional.joined(separator: " ")).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !finalGoal.isEmpty else {
            throw UnbrowseError.invalidJSON("Usage: unbrowse-apple do --goal \"<goal>\" [--url <https://...>] [--clipboard] [--copy] [--notify]")
        }
        let client = UnbrowseNodeClient()
        let data = try await client.doGoal(goal: finalGoal, url: url)
        let text = String(data: data, encoding: .utf8) ?? ""
        if copyResult {
            MacClipboard.writeString(text)
        }
        if notifyResult {
            MacNotifier.notify(title: "Unbrowse", body: UnbrowseResponseStatus.indicatesFailure(data) ? "Route call failed" : "Route call finished")
        }
        print(text)
        if UnbrowseResponseStatus.indicatesFailure(data) {
            exit(1)
        }
    }

    private static func runSearch(_ args: [String]) async throws {
        let query = args.joined(separator: " ").trimmingCharacters(in: .whitespacesAndNewlines)
        let client = UnbrowseNodeClient()
        let data = try await client.search(query: query)
        print(String(data: data, encoding: .utf8) ?? "")
    }

    private static func runCall(_ args: [String]) async throws {
        guard let routeId = args.first else {
            throw UnbrowseError.invalidJSON("Usage: unbrowse-apple call <route-id> [--inputs '<json>']")
        }
        var inputsRaw: String?
        var i = 1
        while i < args.count {
            if args[i] == "--inputs", i + 1 < args.count {
                inputsRaw = args[i + 1]
                i += 2
            } else {
                i += 1
            }
        }
        var inputs: [String: Any] = [:]
        if let inputsRaw {
            guard let data = inputsRaw.data(using: .utf8),
                  let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
            else {
                throw UnbrowseError.invalidJSON("Expected a JSON object for --inputs")
            }
            inputs = obj
        }
        let client = UnbrowseNodeClient()
        let data = try await client.callRoute(id: routeId, inputs: inputs)
        print(String(data: data, encoding: .utf8) ?? "")
        if UnbrowseResponseStatus.indicatesFailure(data) {
            exit(1)
        }
    }
}
