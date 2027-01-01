import AppKit
import SwiftUI

enum Appearance {
    static let key = "appearance"
    static let titles = ["System", "Light", "Dark"]

    @MainActor static func apply(_ choice: Int) {
        NSApp.appearance = choice == 1 ? NSAppearance(named: .aqua) : choice == 2 ? NSAppearance(named: .darkAqua) : nil
    }
}

/// Section boxes sit lighter than the window behind them, in light and dark alike.
enum Surface {
    static let card = dynamic(light: NSColor(white: 1, alpha: 0.92), dark: NSColor(white: 1, alpha: 0.09))
    /// Laid over the window's frosted background.
    static let shade = dynamic(light: NSColor(white: 0, alpha: 0.025), dark: NSColor(white: 0, alpha: 0.28))

    private static func dynamic(light: NSColor, dark: NSColor) -> Color {
        Color(nsColor: NSColor(name: nil) { $0.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? dark : light })
    }
}

enum Glass {
    static let custom = "glassFrost"
    /// System Settings → Appearance → Liquid Glass (0 clear … 1 tinted).
    static let system = "NSGlassTintAmount"
    /// Opacity laid over the blurred desktop. A negative `custom` follows the system.
    static func frost(custom: Double, system: Double) -> Double { (custom < 0 ? system : custom) * 0.9 }
}

enum ConnectionPreference: String, CaseIterable {
    case ask, fromDevice = "from_device", toDevice = "to_device"

    var title: String {
        switch self {
        case .ask: "Ask"
        case .fromDevice: "Keep iD2 Settings"
        case .toDevice: "Restore Saved Settings"
        }
    }
}

enum WriteAccess {
    @MainActor static func confirm(firstLaunch: Bool) -> Bool {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "Allow changes to the iD2?"
        alert.informativeText = (firstLaunch ? "idmix is read-only until you allow changes. " : "") +
            "Allowing changes lets idmix change loudness, switch 48V phantom power, and reroute audio."
        alert.addButton(withTitle: firstLaunch ? "Keep read-only" : "Cancel")
        alert.addButton(withTitle: "Allow changes")
        return alert.runModal() == .alertSecondButtonReturn
    }
}

struct SettingsPage: View {
    @ObservedObject var model: IDMixModel
    @LocalState private var revealSerial = false
    @LocalState private var pendingRate: Int?
    @LocalState private var dimMinimum = -15.0
    @AppStorage(Glass.custom) private var glass = -1.0
    @AppStorage(Glass.system) private var systemGlass = 0.8
    @AppStorage("navText") private var navText = false
    @AppStorage(PeakAverage.key) private var peakAverage = 1.0
    @AppStorage(MeterHistory.shownKey) private var showHistory = true
    @AppStorage(Appearance.key) private var appearance = 0

    private static let rates = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000].map {
        ($0, "\((Double($0) / 1000).formatted(.number.precision(.fractionLength(0...1)))) kHz")
    }

    var body: some View {
        ScrollView {
          HStack(alignment: .top, spacing: 18) {
            VStack(spacing: 18) {
            if !model.demo {
                card("Device Access") {
                    deviceRow("Allow changes") {
                        Toggle("Allow changes", isOn: Binding { model.allowChanges } set: { allow in
                            if !allow || WriteAccess.confirm(firstLaunch: false) {
                                model.setAllowChanges(allow)
                            }
                        })
                        .disabled(model.writesForced)
                    }
                    Text(model.writesForced
                         ? "Forced on by IDMIX_ENABLE_WRITES=1."
                         : "Changes to this switch take effect after reopening idmix.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                    if model.allowChanges != model.writes && !model.writesForced {
                        Button("Quit idmix") { NSApp.terminate(nil) }
                    }
                }
            }
            card("Appearance") {
                LabeledContent("Mode") {
                    Picker("Mode", selection: Binding { appearance } set: { appearance = $0; Appearance.apply($0) }) {
                        ForEach(0..<3, id: \.self) { Text(Appearance.titles[$0]).tag($0) }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    .fixedSize()
                }
                deviceRow("Text instead of icons in the top bar") {
                    Toggle("Text instead of icons in the top bar", isOn: $navText)
                }
                deviceRow("Follow macOS glass setting") {
                    Toggle("Follow macOS glass setting", isOn: Binding { glass < 0 } set: { glass = $0 ? -1 : systemGlass })
                }
                LabeledContent("Window frost") {
                    Slider(value: Binding { glass < 0 ? systemGlass : glass } set: { glass = $0 }, in: 0...1)
                        .frame(width: 170)
                        .disabled(glass < 0)
                        .accessibilityLabel("Window frost")
                }
            }
            card("Device") {
                LabeledContent("Interface", value: model.demo ? "iD2 MK3 (simulated)" : "iD2 MK3")
                if !model.demo {
                    LabeledContent("Serial number") {
                        if revealSerial {
                            Text(model.serial.isEmpty ? "Unavailable" : model.serial).textSelection(.enabled)
                        } else {
                            Text("Hidden").foregroundStyle(.secondary)
                        }
                        Button(revealSerial ? "Hide" : "Show") { revealSerial.toggle() }
                            .accessibilityLabel(revealSerial ? "Hide serial number" : "Show serial number")
                    }
                    LabeledContent("Firmware", value: model.firmware.isEmpty ? "Unavailable" : model.firmware)
                }
                LabeledContent("Device writes", value: model.demo ? "Simulated · No hardware access" : model.writes ? "Enabled" : "Read-only")
            }
            card("Clock and Optical Input") {
                ControlChoice(model: model, title: "Sample rate", control: "SampleRate", choices: Self.rates) {
                    pendingRate = $0
                }
                ControlChoice(model: model, title: "Clock source", control: "ClockSource", choices: [(0, "Internal"), (1, "Optical")],
                              unavailable: model.flag("DigitalLock") ? nil : 1)
                    .help("An optical clock can only be selected while the interface has a locked optical signal.")
                LabeledContent("Optical clock", value: model.flag("DigitalLock") ? "Locked" : "No signal")
                ControlChoice(model: model, title: "Optical input", control: "OpticalInMode", choices: [(0, "ADAT"), (1, "S/PDIF")])
            }
            card("Front Panel") {
                ControlChoice(model: model, title: "Front panel meters", control: "FrontMeterSource", choices: [(0, "Main"), (1, "Phones")])
                ControlChoice(model: model, title: "FN button", control: "FnAssign", choices: [
                    (0x00ff_0000, "Unassigned"), (0x0004_0002, "Mute"), (0x0004_0003, "Dim"),
                    (0x0004_0000, "Mono"), (0x0004_0001, "M/S mode"), (0x0004_0005, "Talkback"),
                    (0x0004_0014, "Reference level"), (0x0008_0001, "Monitor correction")
                ])
                deviceToggle("Volume knob press mutes", "GlobalMute")
                LabeledContent("Global mute active", value: model.flag("GlobalMuteActive") ? "Yes" : "No")
            }
            }
            VStack(spacing: 18) {
            card("Listening") {
                LabeledContent("Dim amount") {
                    let amount = model.number("DimAmount")
                    Slider(value: Binding { model.number("DimAmount") } set: { model.set("DimAmount", $0) },
                           in: min(dimMinimum, amount)...0, step: 1)
                        .onChange(of: amount, initial: true) { _, db in dimMinimum = min(dimMinimum, db) }
                        .frame(maxWidth: 170)
                        .accessibilityLabel("Dim amount")
                        .accessibilityValue(decibels(amount))
                        .disabled(!model.editable)
                    Text(decibels(amount)).monospacedDigit().foregroundStyle(.secondary)
                }
                ControlChoice(model: model, title: "Mono channel", control: "MonoChannel", choices: [(1, "Left"), (0, "Centre"), (2, "Right")])
                deviceToggle("Mid/side", "MidSide")
                ControlChoice(model: model, title: "Talkback source", control: "TalkbackSource", choices:
                    [(57, "None"), (0, "Input 1"), (1, "Input 2")] + (2...9).map { ($0, "Dig \($0 - 1)") }
                )
                deviceToggle("Volume recall", "VolumeRecall")
                    .help("Restore the saved monitor level when the iD2 connects.")
            }
            card("Meters") {
                deviceRow("Level history") {
                    Toggle("Level history", isOn: $showHistory)
                }
                LabeledContent("Level number averaging") {
                    Slider(value: $peakAverage, in: 0...5, step: 0.1)
                        .frame(maxWidth: 170)
                        .accessibilityLabel("Level number averaging")
                    Text(peakAverage == 0 ? "Off" : "\(peakAverage.formatted(.number.precision(.fractionLength(1)))) s")
                        .monospacedDigit().foregroundStyle(.secondary).frame(width: 40, alignment: .trailing)
                }
                MeterSettings(style: model.meters.style)
            }
            card("idmix") {
                LabeledContent("When settings differ on connect") {
                    Picker("When settings differ on connect", selection: Binding { model.connectionPreference } set: { model.setConnectionPreference($0) }) {
                        ForEach(ConnectionPreference.allCases, id: \.self) { Text($0.title).tag($0) }
                    }
                    .labelsHidden()
                    .fixedSize()
                }
                LabeledContent("48V safety hold") {
                    Stepper(value: Binding { model.phantomHold } set: { model.setPhantomHold($0) }, in: 0...10, step: 0.1) {
                        Text(model.phantomHold == 0 ? "Click to enable" : "\(model.phantomHold.formatted(.number.precision(.fractionLength(1)))) s")
                            .monospacedDigit()
                    }
                    .accessibilityLabel("48V safety hold time")
                    .help("Hold the 48V button for this long to enable phantom power. Zero allows a click.")
                }
            }
            }
          }
          .labeledContentStyle(SettingsRow())
          .frame(maxWidth: 1000)
          .padding(20)
          .frame(maxWidth: .infinity)
        }
        .onDisappear { revealSerial = false }
        .confirmationDialog("Change sample rate?", isPresented: Binding(
            get: { pendingRate != nil }, set: { if !$0 { pendingRate = nil } }
        ), titleVisibility: .visible, presenting: pendingRate) { rate in
            Button("Change Sample Rate") { model.set("SampleRate", rate) }
        } message: { _ in
            Text("Changing the sample rate through Core Audio can briefly interrupt playback and recording.")
        }
    }

    private func deviceToggle(_ title: String, _ control: String) -> some View {
        deviceRow(title) {
            Toggle(title, isOn: Binding { model.flag(control) } set: { model.set(control, $0) })
                .disabled(!model.editable)
        }
    }

    private func deviceRow(_ title: String, @ViewBuilder toggle: () -> some View) -> some View {
        LabeledContent(title) { toggle().labelsHidden().toggleStyle(.switch).controlSize(.small) }
    }

    private func card(_ title: String, @ViewBuilder rows: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title).font(.title3.weight(.semibold)).accessibilityAddTraits(.isHeader)
            VStack(alignment: .leading, spacing: 11, content: rows)
                .padding(14)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Surface.card, in: .rect(cornerRadius: 15))
        }
    }
}

private struct SettingsRow: LabeledContentStyle {
    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: 10) {
            configuration.label
            Spacer(minLength: 8)
            configuration.content
        }
        .frame(minHeight: 22)
    }
}

struct ControlChoice: View {
    @ObservedObject var model: IDMixModel
    let title: String
    let control: String
    let choices: [(Int, String)]
    var unavailable: Int? = nil
    var change: ((Int) -> Void)? = nil

    var body: some View {
        let current = model.integer(control, default: Int.min)
        LabeledContent(title) {
            Menu(choices.first { $0.0 == current }?.1 ?? model.display(control) ?? "–") {
                ForEach(choices, id: \.0) { code, name in
                    Button {
                        guard code != current, code != unavailable else { return }
                        if let change { change(code) } else { model.set(control, code) }
                    } label: {
                        if code == current { Label(name, systemImage: "checkmark") } else { Text(name) }
                    }
                    .disabled(code == unavailable)
                }
            }
            .accessibilityLabel(title)
            .accessibilityValue(choices.first { $0.0 == current }?.1 ?? model.display(control) ?? "Unavailable")
            .disabled(!model.editable)
            .fixedSize()
        }
    }
}
