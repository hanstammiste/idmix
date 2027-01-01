import AppKit
import CoreGraphics
import SwiftUI

@main struct IDMixApp: App {
    @NSApplicationDelegateAdaptor private var delegate: ApplicationDelegate
    @StateObject private var model = IDMixModel.shared
    @LocalState private var about = false

    var body: some Scene {
        Window("idmix", id: "console") {
            Desk(model: model)
                .frame(minWidth: 1000, minHeight: 700)
                .containerBackground(.clear, for: .window)
                .sheet(isPresented: $about) { AboutPanel() }
                .defaultAppStorage(model.defaults)
        }
        .defaultSize(width: 1210, height: 840)
        .windowResizability(.contentMinSize)
        .windowStyle(.hiddenTitleBar)
        .commands {
            PresetCommands(model: model)
            CommandGroup(replacing: .appInfo) {
                Button("About idmix") { about = true }
                Button("Check for Updates…") { Task { await model.checkForUpdates() } }
            }
        }

        Window("Output Meters", id: "output-meters") {
            DetachedMeters(model: model)
                .defaultAppStorage(model.defaults)
        }
        .defaultSize(width: 380, height: 330)
        .defaultLaunchBehavior(.suppressed)
        .windowResizability(.contentMinSize)
    }
}

@MainActor final class ApplicationDelegate: NSObject, NSApplicationDelegate {
    private var appearance: NSKeyValueObservation?

    func applicationWillFinishLaunching(_ notification: Notification) {
        let arguments = ProcessInfo.processInfo.arguments
        if let flag = arguments.firstIndex(of: "--write-iconset"), arguments.indices.contains(flag + 1) {
            do { try writeIconset(arguments[flag + 1]) } catch { exit(1) }
            exit(0)
        }
        Appearance.apply(IDMixModel.shared.defaults.integer(forKey: Appearance.key))
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        // The Dock icon follows the app's light or dark look, including the system's changes.
        appearance = NSApp.observe(\.effectiveAppearance, options: [.initial]) { app, _ in
            MainActor.assumeIsolated {
                app.applicationIconImage = appIcon(dark: app.effectiveAppearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua)
            }
        }
        IDMixModel.shared.start()
    }
    func applicationWillTerminate(_ notification: Notification) { IDMixModel.shared.stop() }
}

private enum Page: String, CaseIterable {
    case console = "Console", signal = "Signal map", settings = "Settings"

    var icon: String {
        switch self {
        case .console: "slider.vertical.3"
        case .signal: "point.3.connected.trianglepath.dotted"
        case .settings: "gearshape"
        }
    }
}

private struct Desk: View {
    @ObservedObject var model: IDMixModel
    @LocalState private var page = Page.console
    @LocalState private var consoleTarget: SignalTarget?
    @Environment(\.openWindow) private var openWindow
    @AppStorage(Glass.custom) private var glass = -1.0
    @AppStorage(Glass.system) private var systemGlass = 0.8
    @AppStorage("navText") private var navText = false

    var body: some View {
        VStack(spacing: 0) {
            // Room for the window buttons; drag here to move the window.
            Color.clear.frame(height: 26).contentShape(.rect).gesture(WindowDragGesture())
            if !model.ready || page != .console { TitleRow(title: page.rawValue, navigation: navigation, tools: tools) }
            if !model.writes && !model.demo {
                Button {
                    page = .settings
                } label: {
                    Label("Read-only · To edit the iD2, turn on Allow changes in Settings.", systemImage: "lock")
                }
                    .buttonStyle(.plain)
                    .font(.callout)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 22)
                    .padding(.vertical, 9)
                    .background(.regularMaterial)
            }
            Group {
                if page == .settings {
                    SettingsPage(model: model)
                } else if model.ready {
                    if page == .console {
                        Console(model: model, target: consoleTarget, navigation: navigation, tools: tools)
                    } else {
                        SignalMap(model: model) { target in
                            consoleTarget = target
                            page = .console
                        }
                    }
                } else {
                    ContentUnavailableView {
                        Label("iD2 MK3", systemImage: "hifispeaker.2")
                    } description: {
                        Text(model.status)
                    } actions: {
                        if !model.demo && model.firmware.isEmpty { Button("Try Demo", action: model.startDemo) }
                    }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            Divider()
            HStack(spacing: 7) {
                Image(systemName: model.ready ? "circle.fill" : "circle.dashed")
                    .foregroundStyle(model.ready ? (model.demo ? .blue : .green) : .secondary)
                    .accessibilityHidden(true)
                Text(model.ready || model.demo ? model.status : "iD2 MK3")
                    .lineLimit(1)
                Spacer()
                if model.ready {
                    Text("\(model.display("SampleRate") ?? "–")  /  \(model.display("ClockSource") ?? "–")")
                        .monospacedDigit()
                }
            }
            .font(.caption)
            .foregroundStyle(.secondary)
            .padding(.horizontal, 22)
            .frame(height: 32)
        }
        .ignoresSafeArea(.container, edges: .top)
        .background {
            ZStack {
                DesktopBackdrop(wantsMeters: page == .console)
                Color(nsColor: .windowBackgroundColor).opacity(Glass.frost(custom: glass, system: systemGlass))
                Surface.shade
            }
            .ignoresSafeArea()
        }
        .onChange(of: model.demo) { _, _ in Appearance.apply(model.defaults.integer(forKey: Appearance.key)) }
        .sheet(item: $model.syncRequest) { SyncSheet(model: model, request: $0) }
        .sheet(item: $model.presetDialog) { PresetSheet(model: model, dialog: $0) }
        .alert(item: $model.notice) { notice in
            if let url = notice.releasesURL {
                Alert(title: Text(notice.title), message: Text(notice.message),
                      primaryButton: .default(Text("Open Releases")) { NSWorkspace.shared.open(url) },
                      secondaryButton: .cancel())
            } else {
                Alert(title: Text(notice.title), message: Text(notice.message))
            }
        }
        .alert("Replace mixer preset?", isPresented: Binding(
            get: { model.presetOverwrite != nil },
            set: { if !$0 { model.presetOverwrite = nil } }
        ), presenting: model.presetOverwrite) { name in
            Button("Cancel", role: .cancel) {}
            Button("Replace", role: .destructive) { model.savePreset(name, overwrite: true) }
        } message: { name in
            Text("A mixer preset named \(name) already exists.")
        }
    }

    private var navigation: AnyView {
        AnyView(HStack(spacing: 4) {
            ForEach(Page.allCases, id: \.self) { item in
                Button {
                    consoleTarget = nil
                    page = item
                } label: {
                    Group {
                        if navText { Text(item.rawValue).fixedSize() }
                        else { Image(systemName: item.icon).font(.system(size: 18)) }
                    }
                    .frame(minWidth: 34, minHeight: 20)
                }
                .buttonStyle(KeyStyle(on: page == item))
                .accessibilityLabel(item.rawValue)
                .accessibilityAddTraits(page == item ? .isSelected : [])
                .help(item.rawValue)
            }
        })
    }

    private var tools: AnyView {
        AnyView(HStack(spacing: 6) {
            SmartGainButton(model: model, state: model.smartGain)
            Button { openWindow(id: "output-meters") } label: { Image(systemName: "chart.bar.fill") }
                .help("Open detachable output meters")
                .accessibilityLabel("Output Meters")
                .disabled(!model.ready)
        }
        .buttonStyle(KeyStyle(on: false)))
    }
}

/// The console's title row for the other pages, so the navigation never moves.
struct TitleRow: View {
    static let mixWidth: CGFloat = 256
    let title: String
    let navigation: AnyView
    let tools: AnyView

    var body: some View {
        HStack(alignment: .center, spacing: 18) {
            HStack {
                Text(title).font(.title3.weight(.semibold)).fixedSize()
                    .frame(width: 80, alignment: .leading)
                Spacer()
                navigation
                Spacer()
                Color.clear.frame(width: Self.mixWidth, height: 1)
            }
            HStack {
                Spacer(minLength: 0)
                tools
            }
            .frame(width: 210)
        }
        .frame(height: 30)
        .padding(.horizontal, 20)
        .padding(.top, 2)
    }
}

private struct SyncSheet: View {
    let model: IDMixModel
    let request: SyncRequest

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Sync the iD2?").font(.title2.weight(.semibold))
            Text("The connected iD2 differs from the last settings saved on this Mac.")
                .foregroundStyle(.secondary)
            ScrollView {
                VStack(alignment: .leading, spacing: 7) {
                    ForEach(Array(request.differences.enumerated()), id: \.offset) { _, difference in
                        Text(difference).textSelection(.enabled)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(12)
            }
            .frame(height: 180)
            .background(.quaternary.opacity(0.35), in: .rect(cornerRadius: 8))
            HStack {
                Button("Don’t Sync") { model.sync("skip") }
                Spacer()
                Button("Restore Saved") { model.sync("to_device") }.disabled(!model.writes)
                Button("Keep iD2 Settings") { model.sync("from_device") }.keyboardShortcut(.defaultAction)
            }
        }
        .padding(24)
        .frame(width: 580)
        .interactiveDismissDisabled()
    }
}

struct DesktopBackdrop: NSViewRepresentable {
    let wantsMeters: Bool
    var detached = false
    var reportVisibility: ((Bool) -> Void)? = nil

    func makeNSView(context: Context) -> BackdropView {
        let view = BackdropView()
        view.detached = detached
        view.wantsMeters = wantsMeters
        view.reportVisibility = reportVisibility
        view.material = .underWindowBackground
        view.blendingMode = .behindWindow
        view.state = .active
        return view
    }

    func updateNSView(_ view: BackdropView, context: Context) {
        view.wantsMeters = wantsMeters
        view.reportVisibility = reportVisibility
        view.visibilityChanged()
    }

    static func dismantleNSView(_ view: BackdropView, coordinator: ()) {
        IDMixModel.shared.showMeters(false, detached: view.detached)
    }

    final class BackdropView: NSVisualEffectView {
        var wantsMeters = true
        var detached = false
        var reportVisibility: ((Bool) -> Void)?
        private var placed = false
        private var lastVisibility = false

        override func viewWillMove(toWindow window: NSWindow?) {
            NotificationCenter.default.removeObserver(self)
            super.viewWillMove(toWindow: window)
        }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            guard let window else { visibilityChanged(); return }
            window.backgroundColor = .clear
            window.isOpaque = false
            if !placed && ProcessInfo.processInfo.arguments.contains("--builtin-screen"),
               let screen = NSScreen.screens.first(where: { screen in
                   guard let number = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber else { return false }
                   return CGDisplayIsBuiltin(number.uint32Value) != 0
               }) {
                let size = window.frame.size
                let area = screen.visibleFrame
                window.setFrameOrigin(NSPoint(x: area.midX - size.width / 2, y: area.midY - size.height / 2))
                placed = true
            }
            for name in [NSWindow.didChangeOcclusionStateNotification, NSWindow.didMiniaturizeNotification,
                         NSWindow.didDeminiaturizeNotification, NSWindow.didBecomeKeyNotification] {
                NotificationCenter.default.addObserver(self, selector: #selector(visibilityChanged), name: name, object: window)
            }
            NotificationCenter.default.addObserver(self, selector: #selector(windowClosing), name: NSWindow.willCloseNotification, object: window)
            NotificationCenter.default.addObserver(self, selector: #selector(endAudition), name: NSWindow.didResignKeyNotification, object: window)
            visibilityChanged()
        }

        @objc func visibilityChanged() {
            setWindowVisible(window?.occlusionState.contains(.visible) == true && window?.isMiniaturized == false)
        }

        private func setWindowVisible(_ visible: Bool) {
            IDMixModel.shared.showMeters(visible && wantsMeters, detached: detached)
            if let reportVisibility, lastVisibility != visible {
                lastVisibility = visible
                Task { @MainActor in
                    if lastVisibility == visible { reportVisibility(visible) }
                }
            }
        }

        @objc private func windowClosing() { setWindowVisible(false) }
        @objc private func endAudition() { if !detached { IDMixModel.shared.audition(nil) } }
    }
}
