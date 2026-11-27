# Unbrowse for Apple Intelligence (Mac)

Native macOS integration that connects **Apple Intelligence** (`FoundationModels`), **Siri**, **Spotlight**, and **Shortcuts** (`AppIntents`) to the local Unbrowse node on your Mac (`http://127.0.0.1:7788`).

Apple's on-device language model runs locally on Apple silicon with no cloud API keys, and calls websites through Unbrowse over plain HTTP routes instead of scraping HTML or driving a browser on every request.

## What is included

| Piece | What it does | Requirements |
|---|---|---|
| `unbrowse-apple` CLI | On-device Apple Intelligence (`ask`, `--clipboard`, `--copy`, `--notify`), Touch ID approval (`call --touch-id`), CoreSpotlight route indexing (`spotlight`), 1-click Apple Shortcut installer (`shortcut` + `--mode pcc` Private Cloud Compute), readiness check (`status`), and signed route calls (`do`, `search`, `call`, `tools`) | Apple silicon Mac, macOS 26+ with Apple Intelligence enabled for `ask`; macOS 14+ for `shortcut`/`spotlight`/`do`/`search`/`call` |
| `UnbrowseAppleIntelligence` Swift library | Drop-in `FoundationModels.Tool` array (`UnbrowseTools.all()`), on-device `UnbrowseAppleIntelligenceAgent`, `MacBiometricGate` (Touch ID), `MacSpotlightIndexer`, `UnbrowseFocusFilter`, `ShortcutInstaller`, `MacClipboard`, `UnbrowseOwnerClient`, and signed `UnbrowseNodeClient` | Swift 6, macOS 26+ for `FoundationModels`, macOS 14+ for client & intents |
| `UnbrowseIntents.appex` (`AppIntents`) | Native `AppIntentsExtension` (`Ask Website with Unbrowse`, `Search Unbrowse Routes`, `Run Unbrowse Route`, `Ask Apple Intelligence with Unbrowse`, `UnbrowseRouteEntity`, `UnbrowseShortcuts`) bundled inside `Unbrowse.app/Contents/PlugIns/` on Xcode builds | macOS 14+ (macOS 26+ for the on-device model intent) |

## Quick start

1. Install and open **Unbrowse** on your Mac ([`Unbrowse-macos-arm64.dmg`](https://github.com/unbrowse-ai/unbrowse/releases/latest/download/Unbrowse-macos-arm64.dmg)), or start a node from source (`unbrowse app` / `unbrowse start`).
   The Mac app bundles `unbrowse-apple` beside `unb` and links it into `~/.local/bin` once you accept the terms.
2. Check that Apple Intelligence and your local Unbrowse node are both ready:

```sh
unbrowse-apple status
```

3. Ask Apple Intelligence on-device or install the Apple Shortcut:

```sh
unbrowse-apple ask "What are the top Rust stories on Hacker News right now?" --url "https://hn.algolia.com/?q=rust"
unbrowse-apple shortcut    # builds, Apple-signs, and opens Ask Unbrowse.shortcut in Shortcuts
```

4. Or call the local node directly from a shell or Shortcut:

```sh
unbrowse-apple do --goal "search Hacker News stories" --url "https://hn.algolia.com/?q=rust"
unbrowse-apple search "hacker news"
unbrowse-apple call <route-id> --inputs '{"q":"swift"}'
```

## Using with Apple Shortcuts, Siri, and Spotlight

- **Chaining `unbrowse-apple` with Apple Intelligence's Use Model action in Shortcuts (macOS 26+):**
  1. Open **Shortcuts** on macOS 26 and create a new shortcut.
  2. Add **Run Shell Script** calling `unbrowse-apple do --goal "..." --url "..."` (or `unbrowse-apple ask "..." --url "..."`).
  3. Add Apple's **Use Model** action (choose **On-Device** or **Private Cloud Compute**), pass the Unbrowse JSON output as input, and tell Apple Intelligence how to summarize, extract, or act on it (for example, create a Note, Reminder, or Mail draft).
  4. Pin the shortcut to the menu bar, Spotlight, or trigger it by voice with Siri.
- **Native `AppIntents` for Swift macOS apps & extensions:** the `UnbrowseAppleIntelligence` Swift package exports `UnbrowseDoIntent`, `UnbrowseSearchIntent`, `UnbrowseCallIntent`, `UnbrowseAskAppleIntelligenceIntent`, `UnbrowseRouteEntity`, and `UnbrowseShortcuts` (`AppShortcutsProvider`) for any Swift macOS app or App Intents extension built with Xcode. (`Unbrowse.app` itself uses a Zig window and bundles the `unbrowse-apple` binary.)

## Using in your own Swift / macOS app

Add `integrations/apple-intelligence` as a local or repository Swift Package dependency, then hand `UnbrowseTools.all()` to a `FoundationModels.LanguageModelSession`:

```swift
import FoundationModels
import UnbrowseAppleIntelligence

@available(macOS 26.0, *)
func fetchWithAppleIntelligence() async throws -> String {
    let client = UnbrowseNodeClient() // reads ~/.unbrowse/bridges/agent-0.token or UNBROWSE_AGENT_TOKEN
    let session = LanguageModelSession(
        model: .default,
        tools: UnbrowseTools.all(client: client),
        instructions: UnbrowseAppleIntelligenceAgent.defaultInstructions
    )
    let reply = try await session.respond(
        to: "Find the top Swift stories on https://hn.algolia.com/?q=swift using unbrowse_do."
    )
    return reply.content
}
```

Or use `UnbrowseAppleIntelligenceAgent` directly:

```swift
let agent = UnbrowseAppleIntelligenceAgent()
let answer = try await agent.ask("Summarize the latest posts", url: "https://hn.algolia.com/?q=apple")
```

### Context-budget handling

Apple Intelligence's on-device Foundation Model has a 4,096-token context window. Every `UnbrowseTools` wrapper automatically runs responses through `ResponseCompactor.compactJSON` — omitting raw base64 screenshots and trimming oversized arrays — so multi-step tool calls stay within budget without overflowing the on-device session.

## Security and privacy

- **100% on-device model:** `unbrowse-apple ask` and `UnbrowseAppleIntelligenceAgent` run `SystemLanguageModel.default` locally on Apple silicon. No third-party LLM API key is needed or sent.
- **Signed local requests only:** `UnbrowseNodeClient` implements the node's exact signed-door protocol (`unbrowse/request/v2` HMAC-SHA256 with Keccak-256 `x-unbrowse-key`, verified `unbrowse/reply/v1` via `x-unbrowse-reply`). It never sends a bearer token over the wire and refuses HTTP redirects.
- **Zero-copy token lookup:** Reads `UNBROWSE_AGENT_TOKEN` if set, or the owner's local agent grant (`~/.unbrowse/bridges/agent-0.token`) written by Unbrowse.app and `unbrowse connect`.

## Build and test from source

Requires macOS with Swift 6 (Command Line Tools alone is enough — full Xcode is optional and only needed to extract `Metadata.appintents`).

```sh
cd integrations/apple-intelligence

# Unit tests: Rust-matched Keccak-256 & HMAC vectors, compaction, signed loopback fake node, FoundationModels tools
swift run unbrowse-apple-tests

# Include a live on-device Apple Intelligence tool-calling check (requires macOS 26+ with Apple Intelligence on)
UNBROWSE_LIVE_APPLE_INTELLIGENCE=1 swift run unbrowse-apple-tests

# Build release binary (`unbrowse-apple`)
sh Scripts/build-apple-intelligence.sh
```

`Sources/UnbrowseAppleIntelligence/GeneratedTools.swift` is generated from [`unbrowse-node/agent-api.json`](../../unbrowse-node/agent-api.json) by `python3 unbrowse-sdk/codegen/generate.py`. Never edit it by hand.

See [docs/guides/apple-intelligence.md](../../docs/guides/apple-intelligence.md) for the full Mac user and developer guide.

## Licence

[Apache-2.0](../../LICENSE).
