# Apple Intelligence on Mac

Unbrowse works natively with **Apple Intelligence** on Apple silicon Macs: on-device tool calling through Apple's `FoundationModels` framework, native macOS `AppIntents` for Siri, Spotlight, and Shortcuts, and a zero-dependency Swift package for Mac developers.

Everything stays on your Mac: Apple's on-device model plans and summarizes locally, and your local Unbrowse node (`http://127.0.0.1:7788`) fetches live data from websites over plain HTTP routes. No cloud LLM key is required.

## Requirements

| Feature | macOS version | Hardware / settings |
|---|---|---|
| On-device Apple Intelligence (`unbrowse-apple ask`, `UnbrowseTools`, `UnbrowseAppleIntelligenceAgent`) | macOS 26.0 or later | Apple silicon Mac with **Apple Intelligence** turned on in System Settings > Apple Intelligence & Siri |
| Signed local CLI & Shortcuts actions (`unbrowse-apple do/search/call`, `AppIntents`) | macOS 14.0 or later | Any Mac running the Unbrowse node |

## 1. Install and verify

Download and open the Mac app ([`Unbrowse-macos-arm64.dmg`](https://github.com/unbrowse-ai/unbrowse/releases/latest/download/Unbrowse-macos-arm64.dmg)) and drag it into **Applications**. Once you accept the terms, Unbrowse links `unbrowse`, `unb`, `unbrowse-node`, and `unbrowse-apple` into `~/.local/bin` and adds `~/.local/bin` to your shell `PATH`.

Check that both Apple Intelligence and your local node are ready:

```sh
unbrowse-apple status
```

When everything is wired up, `status` reports:

- `Apple Intelligence: available`
- `Unbrowse node: http://127.0.0.1:7788 (connected)`

If `status` reports that no agent token was found, open Unbrowse.app (or run `unbrowse connect`) so the node writes the local grant (`~/.unbrowse/bridges/agent-0.token`), or export `UNBROWSE_AGENT_TOKEN="$(unbrowse agent token)"`.

## 2. Ask Apple Intelligence with live web data

Run `unbrowse-apple ask` to let macOS's on-device Apple Intelligence model call Unbrowse tools directly:

```sh
unbrowse-apple ask "What are the top Rust stories on Hacker News?" --url "https://hn.algolia.com/?q=rust"
```

What happens under the hood:

1. `unbrowse-apple` opens an on-device `FoundationModels.LanguageModelSession` equipped with Unbrowse's read/call tools (`unbrowse_do`, `unbrowse_search`, `unbrowse_call`, `unbrowse_inspect`, `unbrowse_open`, `unbrowse_logins`, `unbrowse_whoami`).
2. Apple Intelligence decides which tool to call and sends a signed HMAC-SHA256 request (`unbrowse/request/v2`) to your local node.
3. The node replays the learned route over plain HTTP (or learns it once from the page if no route exists yet) and returns a signed reply (`unbrowse/reply/v1`).
4. `ResponseCompactor` shapes the JSON response to fit Apple Intelligence's on-device 4,096-token context window, and the on-device model answers using the real site data.

Pass `--json` for machine-readable output (`{"ok": true, "model": "apple-intelligence-on-device", "answer": "..."}`), `--clipboard` to attach a copied URL or text from the macOS clipboard, `--copy` to copy the answer back to the clipboard, and `--notify` for a macOS Notification Center banner when the call completes.

## 3. MacBook Notch HUD & Menu Bar (`unbrowse-apple notch`)

Launch a native SwiftUI/AppKit Dynamic Island HUD anchored flush with the MacBook Pro / Air camera notch (or top-center pill on external displays):

```sh
unbrowse-apple notch
```

- **Ambient notch wings**: shows live local node status and route count beside the camera notch.
- **Hover, click, or drag-and-drop**: click the notch — or drag any URL from Safari, Chrome, Arc, or Slack onto the notch — to expand an on-device Apple Intelligence prompt panel with one-click clipboard URL paste and answer copy.
- **Menu bar companion**: adds a sparkles status item to toggle the notch HUD, refresh routes, or install the Apple Shortcut.

## 4. Use in Shortcuts, Siri, and Spotlight

### One-click Apple Shortcut (`unbrowse-apple shortcut`)

Generate, Apple-sign (via `/usr/bin/shortcuts sign --mode anyone`), and open a ready-to-import **Ask Unbrowse** shortcut in one command:

```sh
unbrowse-apple shortcut
```

Click **Add Shortcut** in Shortcuts to trigger on-device Apple Intelligence + Unbrowse from **Siri**, **Spotlight**, the **Menu Bar**, or **Quick Actions**.

### Native `UnbrowseIntents.appex` in `Unbrowse.app` and Swift macOS apps

When built with Xcode (such as macOS 26 release builds of `Unbrowse-macos-arm64.dmg`), `Unbrowse.app` also embeds `Contents/PlugIns/UnbrowseIntents.appex` with extracted `Metadata.appintents`, registering four native actions directly in **Siri**, **Spotlight**, and **Shortcuts** the moment you drag `Unbrowse.app` into Applications. The same `AppIntents` types are exported by the `UnbrowseAppleIntelligence` Swift package for any third-party Swift macOS app:

| Action | Siri / Spotlight phrase | What it does |
|---|---|---|
| **Ask Website with Unbrowse** (`UnbrowseDoIntent`) | "Ask a website with Unbrowse" | Calls `unbrowse_do` for a goal and optional URL and returns the site's JSON |
| **Search Unbrowse Routes** (`UnbrowseSearchIntent`) | "Search routes in Unbrowse" | Searches learned and network routes and returns selectable `UnbrowseRouteEntity` items |
| **Run Unbrowse Route** (`UnbrowseCallIntent`) | "Run a route with Unbrowse" | Calls a learned route with optional JSON inputs |
| **Ask Apple Intelligence with Unbrowse** (`UnbrowseAskAppleIntelligenceIntent`) | — | Runs the on-device `FoundationModels` agent with Unbrowse tools (macOS 26+) |

## 4. Embed Unbrowse tools in your Swift Mac app

Any macOS 26+ Swift app can give Apple Intelligence live website access in three lines using the [`UnbrowseAppleIntelligence`](../../integrations/apple-intelligence/README.md) Swift package:

```swift
import FoundationModels
import UnbrowseAppleIntelligence

@available(macOS 26.0, *)
let session = LanguageModelSession(
    model: .default,
    tools: UnbrowseTools.all(),
    instructions: UnbrowseAppleIntelligenceAgent.defaultInstructions
)
let answer = try await session.respond(
    to: "Check the top Swift stories on https://hn.algolia.com/?q=swift"
)
```

Every call uses `UnbrowseNodeClient`, which signs requests with HMAC-SHA256 (`x-unbrowse-key`, `x-unbrowse-time`, `x-unbrowse-nonce`, `x-unbrowse-signature`), verifies every node reply (`x-unbrowse-reply`), never sends bearer tokens over the wire, and refuses redirects.

## 5. Build from source

If you are working from a source checkout rather than the Mac disk image:

```sh
cd integrations/apple-intelligence
swift run unbrowse-apple status
swift run unbrowse-apple ask "What routes do I have?"
swift run unbrowse-apple-tests
```

See [`integrations/apple-intelligence/README.md`](../../integrations/apple-intelligence/README.md) for architecture details and live testing.
