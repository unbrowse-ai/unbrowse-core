import Foundation
import UnbrowseAppleIntelligence

#if canImport(AppKit) && canImport(SwiftUI)
import AppKit
import SwiftUI
import UniformTypeIdentifiers

/// Native MacBook Notch Dynamic Island HUD + Menu Bar companion (`unbrowse-apple notch`).
/// Anchors seamlessly around the MacBook Pro / Air camera notch (or top-center pill on external
/// monitors), expands on hover/click or URL drag-and-drop, and runs on-device Apple Intelligence
/// directly against your local Unbrowse node.
@available(macOS 14.0, *)
@MainActor
final class NotchHUDController: NSObject, NSApplicationDelegate, ObservableObject {
    @Published var isExpanded = false
    @Published var isHovering = false
    @Published var isBusy = false
    @Published var promptText = ""
    @Published var targetURL = ""
    @Published var answerText = ""
    @Published var statusLine = "Connecting…"
    @Published var nodeConnected = false
    @Published var appleIntelligenceAvailable = false
    @Published var routeCount = 0
    @Published var clipboardURLHint: String?
    @Published var copiedToast = false

    private var panel: NotchWindow?
    private var statusItem: NSStatusItem?
    private var geometry: NotchGeometry?
    private var collapseWorkItem: DispatchWorkItem?
    private let client = UnbrowseNodeClient()

    static func launch() {
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        let controller = NotchHUDController()
        app.delegate = controller
        app.run()
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        setupStatusItem()
        setupNotchPanel()
        refreshStatus()
    }

    private func setupStatusItem() {
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        if let button = item.button {
            button.image = NSImage(systemSymbolName: "sparkles", accessibilityDescription: "Unbrowse Apple Intelligence")
            button.toolTip = "Unbrowse · Apple Intelligence Notch HUD"
        }
        let menu = NSMenu()
        menu.addItem(NSMenuItem(title: "Toggle Notch HUD", action: #selector(toggleFromMenu), keyEquivalent: "u"))
        menu.addItem(NSMenuItem(title: "Refresh Node Status", action: #selector(refreshFromMenu), keyEquivalent: "r"))
        menu.addItem(NSMenuItem(title: "Install Apple Shortcut…", action: #selector(installShortcutFromMenu), keyEquivalent: ""))
        menu.addItem(.separator())
        menu.addItem(NSMenuItem(title: "Quit Unbrowse Notch", action: #selector(quitFromMenu), keyEquivalent: "q"))
        for menuItem in menu.items {
            menuItem.target = self
        }
        item.menu = menu
        self.statusItem = item
    }

    private func setupNotchPanel() {
        guard let screen = NSScreen.main ?? NSScreen.screens.first else { return }
        let geo = computeGeometry(for: screen)
        self.geometry = geo

        let win = NotchWindow(contentRect: geo.collapsedFrame)
        let hosting = NSHostingView(rootView: NotchHUDView(controller: self, hasHardwareNotch: geo.hasHardwareNotch, notchWidth: geo.notchWidth))
        hosting.wantsLayer = true
        hosting.layer?.backgroundColor = NSColor.clear.cgColor
        win.contentView = hosting
        win.orderFrontRegardless()
        self.panel = win

        NotificationCenter.default.addObserver(
            forName: NSApplication.didChangeScreenParametersNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor in
                self?.repositionForCurrentScreen()
            }
        }
    }

    private func computeGeometry(for screen: NSScreen) -> NotchGeometry {
        let topLeft = screen.auxiliaryTopLeftArea
        let topRight = screen.auxiliaryTopRightArea
        let safeTop = Double(screen.safeAreaInsets.top)
        return NotchGeometry.compute(
            screenFrame: screen.frame,
            auxiliaryTopLeft: topLeft,
            auxiliaryTopRight: topRight,
            safeAreaTop: safeTop
        )
    }

    private func repositionForCurrentScreen() {
        guard let screen = NSScreen.main ?? NSScreen.screens.first, let panel else { return }
        let geo = computeGeometry(for: screen)
        self.geometry = geo
        let frame = isExpanded ? geo.expandedFrame : geo.collapsedFrame
        panel.setFrame(frame, display: true)
    }

    func expand(activate: Bool = true) {
        collapseWorkItem?.cancel()
        clipboardURLHint = MacClipboard.readHTTPURL()
        guard let panel, let geo = geometry else { return }
        if !isExpanded {
            isExpanded = true
            NSAnimationContext.runAnimationGroup { ctx in
                ctx.duration = 0.24
                ctx.timingFunction = CAMediaTimingFunction(name: .easeOut)
                panel.animator().setFrame(geo.expandedFrame, display: true)
            }
        }
        if activate {
            NSApp.activate(ignoringOtherApps: true)
            panel.makeKeyAndOrderFront(nil)
        }
    }

    func collapse() {
        collapseWorkItem?.cancel()
        guard let panel, let geo = geometry else { return }
        if isExpanded {
            isExpanded = false
            NSAnimationContext.runAnimationGroup { ctx in
                ctx.duration = 0.20
                ctx.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
                panel.animator().setFrame(geo.collapsedFrame, display: true)
            }
        }
    }

    func handleHover(_ hovering: Bool) {
        isHovering = hovering
        if hovering {
            collapseWorkItem?.cancel()
        } else if isExpanded && !isBusy && promptText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && answerText.isEmpty {
            let work = DispatchWorkItem { [weak self] in
                Task { @MainActor in
                    guard let self, !self.isHovering, !self.isBusy else { return }
                    self.collapse()
                }
            }
            collapseWorkItem = work
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.9, execute: work)
        }
    }

    func acceptDroppedURL(_ urlString: String) {
        let trimmed = urlString.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        targetURL = trimmed
        expand(activate: true)
    }

    func refreshStatus() {
        #if canImport(FoundationModels)
        if #available(macOS 26.0, *) {
            appleIntelligenceAvailable = UnbrowseAppleIntelligenceAgent.availability().isAvailable
        }
        #endif
        clipboardURLHint = MacClipboard.readHTTPURL()

        Task {
            do {
                _ = try await client.whoami()
                let routes = (try? await client.searchRoutes(query: "")) ?? []
                await MainActor.run {
                    self.nodeConnected = true
                    self.routeCount = routes.count
                    self.statusLine = self.appleIntelligenceAvailable
                        ? "On-device ready · \(routes.count) routes"
                        : "Node live · \(routes.count) routes"
                }
            } catch {
                await MainActor.run {
                    self.nodeConnected = false
                    self.statusLine = "Start Unbrowse.app (127.0.0.1:7788)"
                }
            }
        }
    }

    func submitPrompt() {
        let prompt = promptText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !prompt.isEmpty, !isBusy else { return }
        let urlArg = targetURL.trimmingCharacters(in: .whitespacesAndNewlines)
        isBusy = true
        answerText = ""
        statusLine = "Apple Intelligence thinking…"

        Task {
            do {
                let output: String
                #if canImport(FoundationModels)
                if #available(macOS 26.0, *), appleIntelligenceAvailable {
                    let agent = UnbrowseAppleIntelligenceAgent(client: client)
                    output = try await agent.ask(prompt, url: urlArg.isEmpty ? nil : urlArg)
                } else {
                    let data = try await client.doGoal(goal: prompt, url: urlArg.isEmpty ? nil : urlArg)
                    output = ResponseCompactor.compactJSON(data, maxChars: 2400)
                }
                #else
                let data = try await client.doGoal(goal: prompt, url: urlArg.isEmpty ? nil : urlArg)
                output = ResponseCompactor.compactJSON(data, maxChars: 2400)
                #endif
                await MainActor.run {
                    self.answerText = output
                    self.isBusy = false
                    self.statusLine = "Answered on-device"
                }
            } catch {
                await MainActor.run {
                    self.answerText = "Error: \(error.localizedDescription)"
                    self.isBusy = false
                    self.statusLine = "Call failed"
                }
            }
        }
    }

    func copyAnswer() {
        guard !answerText.isEmpty else { return }
        MacClipboard.writeString(answerText)
        copiedToast = true
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { [weak self] in
            self?.copiedToast = false
        }
    }

    func installShortcut() {
        Task.detached {
            do {
                _ = try ShortcutInstaller.installAndOpen()
                await MainActor.run {
                    self.statusLine = "Opened Ask Unbrowse.shortcut in Shortcuts"
                }
            } catch {
                await MainActor.run {
                    self.statusLine = "Shortcut error: \(error.localizedDescription)"
                }
            }
        }
    }

    @objc private func toggleFromMenu() {
        if isExpanded { collapse() } else { expand(activate: true) }
    }

    @objc private func refreshFromMenu() {
        refreshStatus()
    }

    @objc private func installShortcutFromMenu() {
        installShortcut()
    }

    @objc private func quitFromMenu() {
        NSApp.terminate(nil)
    }
}

@available(macOS 14.0, *)
private final class NotchWindow: NSPanel {
    init(contentRect: NSRect) {
        super.init(
            contentRect: contentRect,
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        self.isOpaque = false
        self.backgroundColor = .clear
        self.hasShadow = true
        self.level = .statusBar
        self.hidesOnDeactivate = false
        self.isMovable = false
        self.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle]
    }

    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }
}

@available(macOS 14.0, *)
private struct NotchHUDView: View {
    @ObservedObject var controller: NotchHUDController
    let hasHardwareNotch: Bool
    let notchWidth: Double

    var body: some View {
        ZStack(alignment: .top) {
            UnevenRoundedRectangle(
                topLeadingRadius: hasHardwareNotch ? 0 : 14,
                bottomLeadingRadius: controller.isExpanded ? 24 : 16,
                bottomTrailingRadius: controller.isExpanded ? 24 : 16,
                topTrailingRadius: hasHardwareNotch ? 0 : 14,
                style: .continuous
            )
            .fill(Color.black)
            .overlay(
                UnevenRoundedRectangle(
                    topLeadingRadius: hasHardwareNotch ? 0 : 14,
                    bottomLeadingRadius: controller.isExpanded ? 24 : 16,
                    bottomTrailingRadius: controller.isExpanded ? 24 : 16,
                    topTrailingRadius: hasHardwareNotch ? 0 : 14,
                    style: .continuous
                )
                .stroke(Color.white.opacity(controller.isExpanded ? 0.14 : 0.08), lineWidth: 1)
            )

            if controller.isExpanded {
                expandedContent
            } else {
                collapsedContent
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .onHover { controller.handleHover($0) }
        .onDrop(of: [.url, .utf8PlainText], isTargeted: nil) { providers in
            for provider in providers {
                if provider.canLoadObject(ofClass: URL.self) {
                    _ = provider.loadObject(ofClass: URL.self) { url, _ in
                        if let url {
                            Task { @MainActor in
                                controller.acceptDroppedURL(url.absoluteString)
                            }
                        }
                    }
                    return true
                }
                if provider.canLoadObject(ofClass: String.self) {
                    _ = provider.loadObject(ofClass: String.self) { text, _ in
                        if let text {
                            Task { @MainActor in
                                controller.acceptDroppedURL(text)
                            }
                        }
                    }
                    return true
                }
            }
            return false
        }
    }

    private var collapsedContent: some View {
        HStack(spacing: 0) {
            HStack(spacing: 6) {
                Circle()
                    .fill(controller.isBusy ? Color.orange : (controller.nodeConnected ? Color.green : Color.gray))
                    .frame(width: 7, height: 7)
                Text("unbrowse")
                    .font(.system(size: 11, weight: .semibold, design: .rounded))
                    .foregroundStyle(.white.opacity(0.92))
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.leading, 14)

            if hasHardwareNotch {
                Spacer().frame(width: max(0, notchWidth - 8))
            } else {
                Spacer(minLength: 10)
            }

            HStack(spacing: 5) {
                Image(systemName: controller.isBusy ? "ellipsis.circle.fill" : "sparkles")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(controller.appleIntelligenceAvailable ? Color.cyan : Color.white.opacity(0.65))
                if controller.routeCount > 0 {
                    Text("\(controller.routeCount)")
                        .font(.system(size: 10, weight: .medium, design: .monospaced))
                        .foregroundStyle(.white.opacity(0.75))
                }
            }
            .frame(maxWidth: .infinity, alignment: .trailing)
            .padding(.trailing, 14)
        }
        .frame(maxHeight: .infinity)
        .contentShape(Rectangle())
        .onTapGesture {
            controller.expand(activate: true)
        }
    }

    private var expandedContent: some View {
        VStack(alignment: .leading, spacing: 10) {
            // Top bar tucked cleanly below/around the camera notch.
            HStack(spacing: 8) {
                Circle()
                    .fill(controller.isBusy ? Color.orange : (controller.nodeConnected ? Color.green : Color.red))
                    .frame(width: 8, height: 8)
                Text("Unbrowse · Apple Intelligence")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(.white)
                Spacer()
                Text(controller.statusLine)
                    .font(.system(size: 10, design: .monospaced))
                    .foregroundStyle(.white.opacity(0.65))
                    .lineLimit(1)
                Button(action: { controller.collapse() }) {
                    Image(systemName: "chevron.up.circle.fill")
                        .font(.system(size: 14))
                        .foregroundStyle(.white.opacity(0.65))
                }
                .buttonStyle(.plain)
                .help("Collapse into notch")
            }
            .padding(.top, hasHardwareNotch ? 34 : 14)

            // Prompt input row
            HStack(spacing: 8) {
                TextField("Ask any website on-device…", text: $controller.promptText)
                    .textFieldStyle(.plain)
                    .font(.system(size: 13))
                    .foregroundStyle(.white)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 7)
                    .background(Color.white.opacity(0.10), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    .onSubmit {
                        controller.submitPrompt()
                    }

                Button(action: { controller.submitPrompt() }) {
                    if controller.isBusy {
                        ProgressView()
                            .controlSize(.small)
                            .tint(.white)
                            .frame(width: 28, height: 28)
                    } else {
                        Image(systemName: "arrow.up.circle.fill")
                            .font(.system(size: 22))
                            .foregroundStyle(.cyan)
                    }
                }
                .buttonStyle(.plain)
                .disabled(controller.isBusy || controller.promptText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }

            // Optional target URL bar + quick pills
            HStack(spacing: 6) {
                TextField("Optional https:// URL (or drop link onto notch)", text: $controller.targetURL)
                    .textFieldStyle(.plain)
                    .font(.system(size: 11, design: .monospaced))
                    .foregroundStyle(.white.opacity(0.85))
                    .padding(.horizontal, 8)
                    .padding(.vertical, 5)
                    .background(Color.white.opacity(0.07), in: RoundedRectangle(cornerRadius: 8, style: .continuous))

                if let clipURL = controller.clipboardURLHint, controller.targetURL != clipURL {
                    Button("Paste URL") {
                        controller.targetURL = clipURL
                    }
                    .font(.system(size: 10, weight: .medium))
                    .buttonStyle(.bordered)
                    .controlSize(.mini)
                }

                Button("Shortcut") {
                    controller.installShortcut()
                }
                .font(.system(size: 10, weight: .medium))
                .buttonStyle(.bordered)
                .controlSize(.mini)
                .help("Install Ask Unbrowse into Apple Shortcuts")
            }

            // Answer box
            if !controller.answerText.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    ScrollView {
                        Text(controller.answerText)
                            .font(.system(size: 12))
                            .foregroundStyle(.white.opacity(0.92))
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .textSelection(.enabled)
                    }
                    .frame(maxHeight: 110)

                    HStack {
                        Spacer()
                        Button(controller.copiedToast ? "Copied" : "Copy Answer") {
                            controller.copyAnswer()
                        }
                        .font(.system(size: 10, weight: .medium))
                        .buttonStyle(.bordered)
                        .controlSize(.mini)
                    }
                }
                .padding(8)
                .background(Color.white.opacity(0.07), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            } else {
                Text("Tip: drop any URL onto the notch, or ask about routes already on your local node.")
                    .font(.system(size: 11))
                    .foregroundStyle(.white.opacity(0.5))
                    .padding(.top, 2)
            }

            Spacer(minLength: 0)
        }
        .padding(.horizontal, 16)
        .padding(.bottom, 12)
    }
}
#endif
