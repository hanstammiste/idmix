import SwiftUI

enum Mix: Int, CaseIterable {
    case main, a, b, reverb

    var title: String { ["Main", "Mix A", "Mix B", "Reverb"][rawValue] }
    var tint: Color { [.blue, .purple, .teal, .orange][rawValue] }
    var audition: Int? { switch self { case .a: 30; case .b: 32; default: nil } }
}

struct Console: View {
    @ObservedObject var model: IDMixModel
    let target: SignalTarget?
    let navigation: AnyView
    let tools: AnyView
    @LocalState private var mix: Mix
    @LocalState private var focusedInput: Int?
    @Namespace private var mixes
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    init(model: IDMixModel, target: SignalTarget? = nil, navigation: AnyView, tools: AnyView) {
        self.navigation = navigation
        self.tools = tools
        self.model = model
        self.target = target
        _mix = LocalState(initialValue: target?.selectedMix ?? .main)
        if case .mix(_, let pair?) = target { _focusedInput = LocalState(initialValue: pair * 2) }
    }

    var body: some View {
        GeometryReader { proxy in
            ScrollView {
                HStack(alignment: .top, spacing: 18) {
                    VStack(alignment: .leading, spacing: 18) {
                        inputs
                        Outputs(model: model, target: target)
                    }
                    Monitor(model: model, tools: tools).frame(width: 210)
                        .overlay {
                            RoundedRectangle(cornerRadius: 15).strokeBorder(.tint.opacity(target == .monitor ? 0.6 : 0), lineWidth: 2)
                                .allowsHitTesting(false)
                        }
                }
                .padding([.horizontal, .bottom], 20)
                .padding(.top, 2)
                .frame(height: max(660, proxy.size.height))
            }
            .scrollBounceBehavior(.basedOnSize)
        }
    }

    private var inputs: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Inputs").font(.title3.weight(.semibold)).accessibilityAddTraits(.isHeader)
                    .frame(width: 80, alignment: .leading)
                Spacer()
                navigation
                Spacer()
                HStack(spacing: 4) {
                    ForEach(Mix.allCases, id: \.self) { item in
                        Button { focusedInput = nil; mix = item } label: {
                            Text(item.title)
                                .font(.callout.weight(mix == item ? .semibold : .regular))
                                .foregroundStyle(.primary)
                                .padding(.horizontal, 13)
                                .padding(.vertical, 6)
                                .contentShape(.capsule)
                        }
                        .buttonStyle(.plain)
                        .matchedGeometryEffect(id: item, in: mixes)
                        .accessibilityAddTraits(mix == item ? .isSelected : [])
                    }
                }
                // One highlight that glides to the chosen mix: a soft start and a long ease-out.
                .background {
                    Color.clear
                        .glassEffect(.regular.tint(mix.tint.opacity(0.45)))
                        .matchedGeometryEffect(id: mix, in: mixes, isSource: false)
                        .animation(reduceMotion ? nil : .timingCurve(0.35, 0.2, 0.15, 1, duration: 0.42), value: mix)
                }
                .padding(2)
                .background(.primary.opacity(0.06), in: .capsule)
                .accessibilityElement(children: .contain)
                .accessibilityLabel("Mix")
                .frame(width: TitleRow.mixWidth, alignment: .trailing)
            }
            .frame(height: 30)
            GeometryReader { proxy in
                let strips = model.strips.filter { $0.present && (!$0.linked || $0.input.isMultiple(of: 2)) }
                let count = max(1, strips.count)
                let width = max(74, (proxy.size.width - CGFloat(count - 1)) / CGFloat(count))
                ScrollView(.horizontal) {
                    HStack(spacing: 0) {
                        ForEach(strips) { strip in
                            // The reverb return has no reverb send: its column stays, empty.
                            let empty = mix == .reverb && strip.input >= 16
                            if strip.id != strips.first?.id { Divider().padding(.vertical, 10).opacity(empty ? 0 : 1) }
                            ChannelStrip(model: model, channel: strip, mix: mix)
                                .frame(width: width)
                                .opacity(empty ? 0 : 1)
                                .disabled(empty)
                                .accessibilityHidden(empty)
                                .overlay {
                                    RoundedRectangle(cornerRadius: 8)
                                        .strokeBorder(mix.tint.opacity(target == .mix(mix, pair: strip.input / 2) ? 0.65 : 0), lineWidth: 2)
                                        .allowsHitTesting(false)
                                }
                                .id(strip.input)
                        }
                    }
                    .scrollTargetLayout()
                    .frame(height: max(0, proxy.size.height - 24))
                    .padding(.vertical, 12)
                }
                .scrollPosition(id: $focusedInput, anchor: .center)
                .defaultScrollAnchor(.leading)
            }
            .background(Surface.card, in: .rect(cornerRadius: 15))
        }
    }
}

private struct ChannelStrip: View {
    @ObservedObject var model: IDMixModel
    let channel: MixStrip
    let mix: Mix
    @LocalState private var rename = false
    @LocalState private var name = ""

    private var send: MixStrip.Send {
        (model.strips.first { $0.input == channel.input } ?? channel).mixes[mix.rawValue]
    }
    private var title: String { channel.linked ? channel.pairName : channel.name }
    private var mixEditable: Bool {
        model.editable && !((mix == .reverb || channel.input >= 16) && model.integer("SampleRate") > 96_000)
    }
    private var level: Binding<Double> {
        Binding { send.level } set: { model.mix(mix.rawValue, channel.input, "level", $0) }
    }

    var body: some View {
        VStack(spacing: 8) {
            VStack(spacing: 3) {
                Text(title)
                    .font(.callout.weight(.semibold))
                    .multilineTextAlignment(.center)
                    .lineLimit(2)
                    .frame(height: 32, alignment: .bottom)
                Button {
                    model.link(channel.input / 2, enabled: !channel.linked)
                } label: {
                    Label(channel.linked ? "Stereo" : "Mono", systemImage: channel.linked ? "link" : "link.badge.plus")
                        .labelStyle(.titleAndIcon)
                        .font(.caption2.weight(.semibold))
                        .fixedSize()
                }
                .buttonStyle(KeyStyle(on: channel.linked, tint: .gray))
                .help(channel.linked ? "Stereo pair. Click to split into two mono channels." : "Mono. Click to link with its neighbour as a stereo pair.")
                .accessibilityLabel("\(title) stereo link")
                .accessibilityAddTraits(channel.linked ? .isSelected : [])
            }
            .contextMenu {
                Button(channel.linked ? "Unlink Stereo Pair" : "Link Stereo Pair") {
                    model.link(channel.input / 2, enabled: !channel.linked)
                }
                Button("Rename…") { name = title; rename = true }
            }
            .disabled(!model.editable)
            .popover(isPresented: $rename) {
                VStack(alignment: .leading, spacing: 10) {
                    TextField("Channel name", text: $name)
                        .onSubmit(renameChannel)
                    HStack {
                        Button("Reset") { name = ""; renameChannel() }
                        Spacer()
                        Button("Rename", action: renameChannel).keyboardShortcut(.defaultAction)
                    }
                }
                .padding(16)
                .frame(width: 220)
            }
            FaderColumn(level: level, label: "\(title) level", max: 6, tint: mix.tint) {
                HStack(spacing: 2) {
                    LevelMeter(channel: model.meters.inputs[channel.input])
                    if channel.linked { LevelMeter(channel: model.meters.inputs[channel.input + 1]) }
                }
            }
            .disabled(!mixEditable)
            if !channel.linked && mix != .reverb {
                VStack(spacing: 0) {
                    Fader(value: Binding { (send.pan + 64) / 1.28 }
                          set: { model.mix(mix.rawValue, channel.input, "pan", ($0 * 1.28 - 64).rounded()) },
                          tint: mix.tint, snap: 50, centred: true,
                          nudge: { min(100, max(0, $0 + Double($1) / 1.28)) })
                        .padding(.horizontal, 7)
                        .accessibilityLabel("\(title) pan")
                        .accessibilityValue(panText)
                        .help("Pan · ⌥-scroll for single steps")
                    Text(panText).font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                }
                .frame(height: 28)
                .disabled(!mixEditable)
            } else {
                Text(mix == .reverb ? "Post-pan" : "L / R")
                    .font(.caption2).foregroundStyle(.secondary).frame(height: 28)
            }
            HStack(spacing: 4) {
                if mix != .reverb {
                    StripKey("M", name: "\(title) Mute", on: send.muted, tint: .red) {
                        model.mix(mix.rawValue, channel.input, "mute", !send.muted)
                    }
                }
                if mix == .main {
                    StripKey("S", name: "\(title) Solo", on: channel.solo, tint: .orange) {
                        model.mix(mix.rawValue, channel.input, "solo", !channel.solo)
                    }
                }
            }
            .frame(height: 22)
            .disabled(!mixEditable)
            if channel.input < 10 {
                InputPanelButtons(model: model, strip: channel)
            } else {
                Spacer(minLength: 0).frame(height: 22)
            }
        }
        .padding(.horizontal, 5)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(title)
    }

    private var panText: String {
        let pan = Int(send.pan.rounded())
        return pan == 0 ? "C" : pan < 0 ? "L \(-pan)" : "R \(pan)"
    }

    private func renameChannel() {
        model.rename(channel.input / 2, input: channel.linked ? nil : channel.input, name: name)
        rename = false
    }
}

private struct StripKey: View {
    let title: String
    let name: String
    let on: Bool
    let tint: Color
    let action: () -> Void

    init(_ title: String, name: String, on: Bool, tint: Color, action: @escaping () -> Void) {
        self.title = title; self.name = name; self.on = on; self.tint = tint; self.action = action
    }

    var body: some View {
        Button(action: action) {
            Text(title).font(.caption.weight(.semibold)).frame(width: 12)
        }
        .buttonStyle(KeyStyle(on: on, tint: tint))
        .accessibilityLabel(name)
        .accessibilityAddTraits(on ? .isSelected : [])
        .help(name)
    }
}

struct FaderColumn<Bar: View>: View {
    let level: Binding<Double>
    let label: String
    let max: Double
    let tint: Color
    /// dB per Option-scroll step.
    var step = 0.5
    @ViewBuilder let bar: () -> Bar

    var body: some View {
        VStack(spacing: 6) {
            GeometryReader { proxy in
                let height = proxy.size.height
                HStack(spacing: 3) {
                    ZStack {
                        ForEach(marks(height: height), id: \.self) { db in
                            mark(db == -128 ? "−∞" : db > 0 ? "+\(Int(db))" : db == 0 ? "0" : "−\(Int(-db))", at: db, height: height)
                        }
                    }
                    .frame(width: 19)
                    .accessibilityHidden(true)
                    Fader(value: faderBinding(level, max: max), vertical: true, tint: tint,
                          snap: max > 0 ? faderPosition(0, max: max) : nil,
                          nudge: faderNudge(step, max: max))
                        .frame(width: 22, height: height)
                        .accessibilityLabel(label)
                        .accessibilityValue(decibels(level.wrappedValue))
                    bar().padding(.vertical, 5)
                }
                .frame(maxWidth: .infinity)
            }
            .frame(minHeight: 106, maxHeight: .infinity)
            Text(decibels(level.wrappedValue)).font(.caption.weight(.medium).monospacedDigit())
                .accessibilityHidden(true)
        }
    }

    /// Scale numbers in order of importance; each is shown only if it has room.
    private func marks(height: CGFloat) -> [Double] {
        var shown: [Double] = []
        for db in [max, -128, 0, -10, -20, -30, -5, -50, -60, -40, 3] where db <= max {
            let y = (height - Fader.cap) * faderPosition(db, max: max) / 100
            if shown.allSatisfy({ abs((height - Fader.cap) * faderPosition($0, max: max) / 100 - y) >= 10 }) { shown.append(db) }
        }
        return shown
    }

    private func mark(_ title: String, at db: Double, height: CGFloat) -> some View {
        Text(title)
            .font(.system(size: 9, weight: .medium).monospacedDigit())
            .foregroundStyle(.secondary)
            .position(x: 10, y: Fader.cap / 2 + (height - Fader.cap) * (1 - faderPosition(db, max: max) / 100))
    }
}

private let taper: [(Double, Double)] = [(-128, 0), (-60, 6), (-50, 12), (-30, 31), (-20, 43), (-10, 57), (0, 83), (6, 100)]

private func interpolate(_ value: Double, inverse: Bool = false) -> Double {
    for (a, b) in zip(taper, taper.dropFirst()) {
        let (x0, y0) = inverse ? (a.1, a.0) : a
        let (x1, y1) = inverse ? (b.1, b.0) : b
        if value <= x1 { return y0 + (max(value, x0) - x0) / (x1 - x0) * (y1 - y0) }
    }
    return inverse ? 6 : 100
}

private func faderPosition(_ db: Double, max: Double) -> Double {
    interpolate(min(db, max)) / interpolate(max) * 100
}

func faderBinding(_ level: Binding<Double>, max: Double = 0) -> Binding<Double> {
    Binding { faderPosition(level.wrappedValue, max: max) }
    set: { level.wrappedValue = interpolate($0 / 100 * interpolate(max), inverse: true) }
}

/// Fine scroll steps of `step` dB; −∞ jumps to and from −60 dB.
func faderNudge(_ step: Double, max: Double = 0) -> (Double, Int) -> Double {
    { position, steps in
        let db = interpolate(position / 100 * interpolate(max), inverse: true)
        var next = ((Swift.max(db, -60 - step) / step).rounded() + Double(steps)) * step
        if next < -60 { next = -128 }
        return faderPosition(next, max: max)
    }
}

func decibels(_ value: Double) -> String {
    value <= -128 ? "−∞ dB" : "\(value.formatted(.number.precision(.fractionLength(0...1)))) dB"
}
