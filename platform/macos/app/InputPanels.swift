import AppKit
import SwiftUI

struct InputPanelButtons: View {
    enum Panel: String { case pre = "Pre", fx = "FX" }

    let model: IDMixModel
    let strip: MixStrip
    @LocalState private var active: Panel?

    var body: some View {
        HStack(spacing: 3) {
            key(.pre, label: "Input controls")
            key(.fx, label: "Input processing")
        }
        .controlSize(.mini)
        .frame(height: 22)
        .popover(isPresented: Binding(get: { active != nil }, set: { if !$0 { active = nil } })) {
            if let active { InputPanel(model: model, stripInput: strip.input, panel: active).id(active) }
        }
    }

    private func key(_ panel: Panel, label: String) -> some View {
        Button(panel.rawValue) { active = panel }
            .buttonStyle(.bordered)
            .accessibilityLabel(label)
            .help(label)
    }
}

private struct InputPanel: View {
    @ObservedObject var model: IDMixModel
    let stripInput: Int
    let panel: InputPanelButtons.Panel
    @LocalState private var right = false

    var body: some View {
        if let strip = model.strips.first(where: { $0.input == stripInput && $0.present }) {
            let individualMics = strip.input < 2 && strip.linked
            let index = individualMics && right ? strip.input + 1 : strip.input
            let input = InputControls(model: model, index: index)
            let name = strip.linked ? strip.pairName : strip.name
            VStack(alignment: .leading, spacing: 14) {
                HStack {
                    Text(panel == .pre ? "\(name) · Input" : "\(name) · Processing")
                        .font(.headline).accessibilityAddTraits(.isHeader)
                    Spacer()
                    if individualMics {
                        Picker("Input", selection: $right) {
                            Text("Input 1").tag(false)
                            Text("Input 2").tag(true)
                        }
                        .pickerStyle(.segmented).fixedSize()
                    } else if strip.linked {
                        Text("Stereo pair").font(.caption).foregroundStyle(.secondary)
                    }
                }
                Divider()
                if panel == .pre {
                    PreampPanel(input: input).id(index)
                } else {
                    InputFXPanel(input: input).id(index)
                }
            }
            .controlSize(.small)
            .padding(16)
            .frame(width: panel == .pre ? 384 : 560)
        }
    }
}

@MainActor struct InputControls {
    let model: IDMixModel
    let index: Int
    var microphone: Bool { index < 2 }
    var dspAvailable: Bool { model.integer("SampleRate") <= 96_000 }

    func key(_ field: String) -> String { "\(field)(\(index))" }

    func flag(_ field: String) -> Binding<Bool> {
        Binding { model.flag(key(field)) } set: { model.set(key(field), $0) }
    }

    func integer(_ field: String, default fallback: Int = 0) -> Binding<Int> {
        Binding { model.integer(key(field), default: fallback) } set: { model.set(key(field), $0) }
    }

    func number(_ field: String, default fallback: Double = 0) -> Binding<Double> {
        Binding { model.number(key(field), default: fallback) } set: { model.set(key(field), $0) }
    }
}

private struct PreampPanel: View {
    /// Redraws on device changes; the plain model reference alone doesn't.
    @ObservedObject private var changes = IDMixModel.shared
    let input: InputControls

    private var glow: Binding<Bool> {
        Binding { input.flag("Hmx").wrappedValue && input.flag("Lift").wrappedValue } set: { enabled in
            input.flag("Hmx").wrappedValue = enabled
            input.flag("Lift").wrappedValue = enabled
        }
    }

    private var cutoff: Binding<Double> {
        let setting = input.integer("HpfFreq", default: 100)
        return Binding { Double(setting.wrappedValue) } set: { setting.wrappedValue = Int($0) }
    }

    /// The original app's preamp character colours, lit only when on.
    private enum Character {
        static let gold = Color(red: 0.91, green: 0.64, blue: 0.24)
        static let sky = Color(red: 0.49, green: 0.77, blue: 0.95)
        static let orange = Color(red: 0.94, green: 0.58, blue: 0.23)
        static let purple = Color(red: 0.65, green: 0.48, blue: 0.88)
    }

    private func chip(_ title: String, detail: String? = nil, on: Bool, fill: AnyShapeStyle, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            VStack(spacing: 1) {
                Text(title).font(.callout.weight(.semibold))
                if let detail { Text(detail).font(.caption2) }
            }
                .fixedSize()
                .frame(maxWidth: detail == nil ? nil : .infinity)
                .foregroundStyle(on ? Color.black.opacity(0.85) : .primary)
                .padding(.horizontal, 10)
                .padding(.vertical, 5)
                .background(on ? fill : AnyShapeStyle(.primary.opacity(0.09)), in: .capsule)
                .contentShape(.capsule)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(on ? .isSelected : [])
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                if input.microphone { PhantomKey(input: input) }
                Spacer()
                Toggle("Input mute", isOn: input.flag("InMute"))
                    .help("Mute the hardware input before all mixes")
            }
            if input.microphone {
                InputSlider("Gain", value: input.number("Gain"), range: 0...75, step: 1, format: "%.0f dB")
                    .help("Analogue gain before conversion; increasing it reduces headroom.")
                InputSlider("Trim", value: input.number("Trim"), range: 0...15, step: 1, format: "%.0f dB")
                    .help("Digital gain after conversion. Trim cannot recover a clipped recording.")
                Divider()
                VStack(alignment: .leading, spacing: 5) {
                    Text("ORBIT").font(.callout.weight(.medium))
                    let impedance = input.integer("Impedance")
                    HStack(spacing: 6) {
                        ForEach([(0, "Punch", "2.8 kΩ", Character.sky), (1, "Smooth", "1.2 kΩ", Character.orange),
                                 (3, "Vintage", "220 Ω", Character.purple)], id: \.0) { code, name, ohms, colour in
                            chip(name, detail: ohms, on: impedance.wrappedValue == code, fill: AnyShapeStyle(colour)) {
                                impedance.wrappedValue = code
                            }
                        }
                    }
                }
                .help("Preamp impedance")
                HStack(spacing: 5) {
                    chip("HMX", on: input.flag("Hmx").wrappedValue, fill: AnyShapeStyle(Character.gold)) {
                        input.flag("Hmx").wrappedValue.toggle()
                    }
                    .help("Harmonic saturation")
                    chip("LIFT", on: input.flag("Lift").wrappedValue, fill: AnyShapeStyle(Character.sky)) {
                        input.flag("Lift").wrappedValue.toggle()
                    }
                    .help("High-frequency lift")
                    chip("GLOW", on: glow.wrappedValue, fill: AnyShapeStyle(LinearGradient(
                        colors: [Character.gold, Character.sky], startPoint: .leading, endPoint: .trailing))) {
                        glow.wrappedValue.toggle()
                    }
                    .help("Enable HMX and LIFT together")
                }
                Toggle("High-pass filter", isOn: input.flag("Hpf"))
                InputSlider("Cutoff", value: cutoff, range: 20...250, step: 1, format: "%.0f Hz", logarithmic: true)
                Button("Reset cutoff to 100 Hz") { cutoff.wrappedValue = 100 }
            } else {
                Text("Optical inputs have no analogue preamp. Open FX for digital processing.")
                    .font(.callout).foregroundStyle(.secondary)
            }
        }
        .disabled(!input.model.editable)
    }
}

struct InputSlider: View {
    let title: String
    let value: Binding<Double>
    let range: ClosedRange<Double>
    let step: Double
    let format: String
    let logarithmic: Bool

    init(_ title: String, value: Binding<Double>, range: ClosedRange<Double>, step: Double,
         format: String, logarithmic: Bool = false) {
        self.title = title; self.value = value; self.range = range; self.step = step
        self.format = format; self.logarithmic = logarithmic
    }

    private func change(_ raw: Double) {
        guard raw.isFinite else { return }
        let next = raw.rounded(to: step).clipped(to: range)
        if next != value.wrappedValue { value.wrappedValue = next }
    }

    var body: some View {
        let shown = String(format: format, value.wrappedValue)
        let sliderRange = logarithmic ? log(range.lowerBound)...log(range.upperBound) : range
        let position = Binding {
            let clamped = min(max(value.wrappedValue, range.lowerBound), range.upperBound)
            return logarithmic ? log(clamped) : clamped
        } set: { position in
            change(logarithmic ? exp(position) : position)
        }
        HStack(spacing: 8) {
            Text(title).frame(width: 65, alignment: .leading).accessibilityHidden(true)
            Group {
                if logarithmic { Slider(value: position, in: sliderRange) }
                else { Slider(value: position, in: sliderRange, step: step) }
            }
            .labelsHidden()
            .accessibilityLabel(title)
            .accessibilityValue(shown)
            Text(shown).monospacedDigit().foregroundStyle(.secondary)
                .frame(width: 70, alignment: .trailing).accessibilityHidden(true)
        }
        .font(.callout)
    }
}

private struct PhantomKey: View {
    /// Redraws on device changes; the plain model reference alone doesn't.
    @ObservedObject private var changes = IDMixModel.shared
    private struct Press {
        let start = ContinuousClock.now
        let duration: Double
        let wasOn: Bool
        let keyboard: Bool
    }

    let input: InputControls
    @Environment(\.isEnabled) private var enabled
    @FocusState private var focused: Bool
    @GestureState private var dragging = false
    @LocalState private var blockedMouse = false
    @LocalState private var press: Press?

    private var powered: Bool { input.flag("Phantom").wrappedValue }
    private var available: Bool { enabled && input.model.editable && input.model.hasValue(input.key("Phantom")) }

    var body: some View {
        GeometryReader { proxy in
            TimelineView(.animation(minimumInterval: 1.0 / 30, paused: press == nil || powered)) { _ in
                let progress = holdProgress
                ZStack(alignment: .leading) {
                    Rectangle().fill(Color(red: 0.39, green: 0.12, blue: 0.12))
                    Rectangle().fill(Color(red: 0.70, green: 0.13, blue: 0.17)).frame(width: proxy.size.width * progress)
                    Text(powered ? "48V On" : progress > 0 ? "Holding…" : input.model.phantomHold == 0 ? "48V Off" : "Hold for 48V")
                        .font(.callout.weight(.semibold)).foregroundStyle(.white).frame(maxWidth: .infinity)
                }
                .clipShape(.rect(cornerRadius: 6))
                .overlay {
                    if focused { RoundedRectangle(cornerRadius: 6).strokeBorder(Color.accentColor, lineWidth: 2) }
                }
                .accessibilityHidden(true)
            }
            .contentShape(.rect)
            .gesture(DragGesture(minimumDistance: 0)
                .updating($dragging) { _, state, _ in state = true }
                .onChanged { event in
                    let bounds = CGRect(origin: .zero, size: proxy.size)
                    guard bounds.contains(event.location) else { blockedMouse = true; press = nil; return }
                    if !blockedMouse { begin(keyboard: false) }
                }
                .onEnded { event in
                    if CGRect(origin: .zero, size: proxy.size).contains(event.location) { finish(keyboard: false) }
                    press = nil
                    blockedMouse = false
                })
        }
        .frame(width: 116, height: 28)
        .opacity(available ? 1 : 0.55)
        .focusable(available)
        .focused($focused)
        .onKeyPress(.space, phases: [.down, .up, .repeat]) { key in
            if key.phase == .down { begin(keyboard: true) }
            if key.phase == .up { finish(keyboard: true) }
            return .handled
        }
        .onChange(of: focused) { _, active in if !active && press?.keyboard == true { press = nil } }
        .onChange(of: dragging) { _, active in
            if !active && press?.keyboard != true { press = nil; blockedMouse = false }
        }
        .onChange(of: available) { _, active in if !active { cancel() } }
        .onReceive(NotificationCenter.default.publisher(for: NSWindow.didResignKeyNotification)) { _ in cancel() }
        .onDisappear { cancel() }
        .task(id: press?.start) {
            guard let attempt = press, !attempt.wasOn, attempt.duration > 0 else { return }
            do { try await Task.sleep(until: attempt.start.advanced(by: .seconds(attempt.duration))) } catch { return }
            guard !Task.isCancelled, available, press?.start == attempt.start, !powered else { return }
            input.flag("Phantom").wrappedValue = true
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("48-volt phantom power")
        .accessibilityValue(powered ? "On" : "Off")
        .accessibilityHint(powered ? "Turn off" : "Hold Space for \(input.model.phantomHold.formatted()) seconds to turn on")
        .accessibilityAddTraits(.isButton)
        .accessibilityAction {
            guard available else { return }
            if powered { input.flag("Phantom").wrappedValue = false }
            else if input.model.phantomHold == 0 { input.flag("Phantom").wrappedValue = true }
        }
        .help("Click to turn off. To turn on, hold for \(input.model.phantomHold.formatted()) seconds.")
    }

    private var holdProgress: Double {
        if powered { return 1 }
        guard let press, !press.wasOn, press.duration > 0 else { return 0 }
        let elapsed = press.start.duration(to: .now).components
        return min(1, (Double(elapsed.seconds) + Double(elapsed.attoseconds) / 1e18) / press.duration)
    }

    private func begin(keyboard: Bool) {
        guard available, press == nil else { return }
        press = Press(duration: input.model.phantomHold, wasOn: powered, keyboard: keyboard)
    }

    private func finish(keyboard: Bool) {
        guard let attempt = press, attempt.keyboard == keyboard else { return }
        press = nil
        guard available else { return }
        if attempt.wasOn && powered { input.flag("Phantom").wrappedValue = false }
        else if !attempt.wasOn && attempt.duration == 0 && !powered { input.flag("Phantom").wrappedValue = true }
    }

    private func cancel() {
        if dragging { blockedMouse = true }
        press = nil
    }
}
