import SwiftUI

struct DetachedMeters: View {
    @ObservedObject var model: IDMixModel
    @AppStorage("analysisTab") private var savedTab = AnalysisTab.meters
    @AppStorage("analysisSettings") private var savedSettings = Data()
    @LocalState private var demoTab = AnalysisTab.meters
    @LocalState private var settings = AnalysisSettings()
    @LocalState private var session = AnalysisSession()
    @LocalState private var visible = false
    @LocalState private var showsSettings = false
    @Environment(\.openURL) private var openURL

    private var tab: AnalysisTab { model.demo ? demoTab : savedTab }
    private var configuration: AnalysisConfiguration {
        .init(visible: visible, demo: model.demo, tab: tab, settings: settings,
              gain: undoesMonitor ? Float(pow(10, -monitorAttenuation / 20)) : 1)
    }

    /// Loopback on Main Mix is taken after the monitor level and dim.
    private var followsMonitor: Bool {
        !model.demo && settings.source == .loopback && model.integer("Route(6)", default: -1) == 39
    }
    private var monitorAttenuation: Double {
        model.number("MonitorVolume") + (model.flag("Dim") ? model.number("DimAmount") : 0)
    }
    private var monitorSilent: Bool {
        model.flag("MonitorMute") || model.flag("GlobalMuteActive") || model.number("MonitorVolume") <= -90
    }
    private var undoesMonitor: Bool { followsMonitor && settings.undoMonitor && !monitorSilent }

    var body: some View {
        VStack(spacing: 0) {
            Picker("Output meter display", selection: model.demo ? $demoTab : $savedTab) {
                ForEach(AnalysisTab.allCases, id: \.self) { Text($0.rawValue).tag($0) }
            }
            .labelsHidden()
            .pickerStyle(.segmented)
            .padding(.horizontal, 12)
            .padding(.vertical, 9)
            Divider()
            if tab == .meters {
                if model.ready { bars }
                else { ContentUnavailableView("No iD2 connected", systemImage: "hifispeaker.2") }
            } else {
                analysis
            }
        }
        // idlyser has three panes side by side in its bottom row.
        .frame(minWidth: tab == .meters ? 360 : tab == .total ? 680 : 560,
               minHeight: tab == .meters ? 270 : tab == .total ? AnalysisOverview.minimumWindowHeight : 420)
        .background {
            DesktopBackdrop(wantsMeters: tab == .meters, detached: true) { visible = $0 }.ignoresSafeArea()
        }
        .onChange(of: model.demo, initial: true) {
            settings = model.demo ? AnalysisSettings() : (try? JSONDecoder().decode(AnalysisSettings.self, from: savedSettings)) ?? AnalysisSettings()
        }
        .onChange(of: settings) {
            if !model.demo, let data = try? JSONEncoder().encode(settings) { savedSettings = data }
        }
        .onChange(of: configuration, initial: true) { session.configure(configuration) }
        .onChange(of: tab) { showsSettings = false }
        .onDisappear {
            visible = false
            session.stop()
        }
    }

    private var analysis: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                if model.demo {
                    Label("Demo test signal", systemImage: "waveform")
                } else {
                    Picker("Input", selection: $settings.source) {
                        ForEach(AnalysisSettings.Source.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                    }
                    .fixedSize()
                }
                Spacer()
                if session.status == .live {
                    Text("\(session.rate / 1000, format: .number.precision(.fractionLength(0...2))) kHz")
                        .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                }
                Button("Analysis Settings", systemImage: "slider.horizontal.3") { showsSettings.toggle() }
                    .labelStyle(.iconOnly)
                    .help("Analysis Settings")
                    .popover(isPresented: $showsSettings, arrowEdge: .bottom) {
                        AnalysisControlPanel(tab: tab, settings: $settings)
                    }
            }
            if session.status == .live {
                HStack(spacing: 12) {
                    Text("Dropped samples: \(session.dropped)")
                        .foregroundStyle(session.dropped == 0 ? Color.secondary : Color.orange)
                        .help("Input samples lost to an overrun, Core Audio render failure or timestamp gap. Discontinuities of unknown size count once.")
                    Text("OVR L: \(session.overLeft)   R: \(session.overRight)")
                        .foregroundStyle(session.overLeft == 0 && session.overRight == 0 ? Color.secondary : Color.orange)
                        .help("Counts runs of three or more consecutive full-scale samples per channel.")
                    if session.displayDropped > 0 {
                        Text("Scope samples missed: \(session.displayDropped)").foregroundStyle(.orange)
                    }
                }
                .font(.caption.monospacedDigit())
            }
            if !model.demo, settings.source == .loopback,
               model.integer("Route(6)", default: -1) != 39, let route = model.display("Route(6)") {
                let right = model.display("Route(7)") ?? route
                Label("Measuring \(route == right ? route : "\(route) / \(right)"), not Main Mix.",
                      systemImage: "info.circle")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            if followsMonitor {
                if monitorSilent {
                    Label("The monitor is muted or fully down, so Loopback is silent.", systemImage: "speaker.slash")
                        .font(.caption)
                        .foregroundStyle(.orange)
                } else {
                    Toggle("Undo monitor level (\(-monitorAttenuation, format: .number.sign(strategy: .always()).precision(.fractionLength(0))) dB)",
                           isOn: $settings.undoMonitor)
                        .font(.caption)
                        .help("Loopback on Main Mix follows the monitor level and dim. This adds it back, so the readings show the mix itself.")
                }
            }
            Group {
                switch session.status {
                case .live:
                    if let presentation = session.presentation {
                        analysisPlot(presentation).id(ObjectIdentifier(presentation))
                    }
                case .connecting, .idle:
                    ContentUnavailableView("Waiting for audio", systemImage: "waveform")
                case .unavailable(let description):
                    ContentUnavailableView("Audio input unavailable", systemImage: "waveform.slash", description: Text(description))
                case .needsPermission, .denied:
                    ContentUnavailableView {
                        Label("Microphone Access", systemImage: "mic.slash")
                    } description: {
                        Text("macOS requires microphone access to read Loopback and Mic inputs. idmix never records, stores or sends audio.")
                    } actions: {
                        if session.status == .needsPermission {
                            Button("Allow Microphone Access") { session.requestPermission() }
                        } else {
                            Button("Open Microphone Privacy Settings") {
                                if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone") {
                                    openURL(url)
                                }
                            }
                        }
                    }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .padding(12)
    }

    @ViewBuilder private func analysisPlot(_ presentation: AnalysisPresentation) -> some View {
        switch tab {
        case .meters: EmptyView()
        case .total: AnalysisOverview(session: session, presentation: presentation)
        case .vector:
            VStack(alignment: .leading, spacing: 6) {
                AnalysisVectorPlot(presentation: presentation, settings: settings, ticker: session.renderTick)
                if settings.phaseMeter {
                    Text("Stereo correlation").font(.caption).foregroundStyle(.secondary)
                    AnalysisPhaseMeter(presentation: presentation, correlation: session.levels.correlation, ticker: session.renderTick)
                }
            }
        case .spectrum:
            AnalysisSpectrumPlot(presentation: presentation, rate: session.rate, ticker: session.renderTick, settings: settings)
        }
    }

    private var bars: some View {
            HStack(spacing: 18) {
                VStack(alignment: .trailing) {
                    Text("0")
                    Spacer()
                    Text("−18")
                    Spacer()
                    Text("−60")
                }
                .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                .padding(.bottom, 40)
                ForEach(OutputPair.all) { pair in
                    VStack(spacing: 8) {
                        HStack(spacing: 4) {
                            ForEach(0..<2, id: \.self) { side in
                                VStack(spacing: 4) {
                                    LevelMeter(channel: model.meters.outputs[pair.left + side], width: 23)
                                    Text(side == 0 ? "L" : "R").font(.caption2).foregroundStyle(.secondary)
                                }
                            }
                        }
                        Label(pair.title, systemImage: pair.icon)
                            .font(.callout.weight(.medium))
                            .fixedSize()
                    }
                    .frame(maxWidth: .infinity)
                    .accessibilityElement(children: .contain)
                }
            }
            .padding(22)
    }
}

struct AboutPanel: View {
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("idmix").font(.largeTitle.weight(.semibold)).accessibilityAddTraits(.isHeader)
            if let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String {
                Text("Version \(version)").foregroundStyle(.secondary)
            }
            Text("Unofficial control panel for the Audient iD2 MK3. Not affiliated with Audient. Other models are untested.")
                .fixedSize(horizontal: false, vertical: true)
            Text("Developed by hanstammiste · GPL-3.0-or-later").font(.callout).foregroundStyle(.secondary)
            HStack {
                if let url = URL(string: "https://github.com/hanstammiste/idmix") { Link("Project on GitHub", destination: url) }
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.defaultAction)
            }
        }
        .padding(24)
        .frame(width: 380)
    }
}
