import SwiftUI

struct Monitor: View {
    @ObservedObject var model: IDMixModel
    let tools: AnyView
    @AppStorage(MeterHistory.shownKey) private var showHistory = true
    @LocalState private var reference = false

    private var level: Binding<Double> {
        Binding { model.number("MonitorVolume", default: -128) } set: { model.set("MonitorVolume", $0.rounded()) }
    }

    private var referenceLevel: Binding<Double> {
        Binding { model.number("ReferenceLevel", default: -128) } set: { model.set("ReferenceLevel", ($0 * 10).rounded() / 10) }
    }

    private var alt: Bool { model.flag("AltSpeakers") }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Monitor").font(.title3.weight(.semibold)).accessibilityAddTraits(.isHeader)
                Spacer(minLength: 2)
                tools
            }
            .frame(height: 30)
            VStack(alignment: .leading, spacing: 7) {
                ControlChoice(model: model, title: alt ? "ALT speakers" : "Main speakers", control: "MonitorSource",
                              choices: [(28, "Main Mix"), (30, "Mix A"), (32, "Mix B"), (12, "Computer 1+2")])
                    .font(.caption)
                    .disabled(model.auditionSource != nil)
                HStack(alignment: .firstTextBaseline, spacing: 4) {
                    Text(level.wrappedValue <= -128 ? "−∞" : level.wrappedValue.formatted(.number.precision(.fractionLength(0))))
                        .font(.system(size: 48, weight: .medium).monospacedDigit()).tracking(-2)
                    Text("dB").font(.callout.weight(.medium)).foregroundStyle(.secondary)
                }
                .accessibilityHidden(true)
                MonitorKnob(value: faderBinding(level), nudge: faderNudge(1))
                    .frame(maxWidth: .infinity)
                    .accessibilityLabel("Monitor level")
                    .accessibilityValue(decibels(level.wrappedValue))
                    .help("Drag up or down · ⌥-scroll for 1 dB steps")
                    .disabled(!model.editable)
                HStack(spacing: 6) {
                    toggle("Mute", control: "MonitorMute", icon: "speaker.slash", tint: .red)
                    toggle("Dim", control: "Dim", icon: "speaker.wave.1", tint: .orange)
                }
                Divider()
                HStack(spacing: 4) {
                    toggle("Mono", control: "Mono", icon: "circle.lefthalf.filled", tint: .blue)
                    toggle("Talk", control: "TalkbackOn", icon: "mic", tint: .green)
                    toggle("ALT", control: "AltSpeakers", icon: "arrow.left.arrow.right", tint: .purple)
                }
                HStack(spacing: 5) {
                    toggle("Reference", control: "Reference", icon: "scope", tint: .teal)
                        .help("Jump to the reference level. Press again to return to your previous level.")
                    Button { reference = true } label: {
                        Text(decibels(referenceLevel.wrappedValue))
                            .font(.caption.monospacedDigit())
                            .padding(.horizontal, 4)
                    }
                    .buttonStyle(.bordered)
                    .accessibilityLabel("Set reference level")
                    .accessibilityValue(decibels(referenceLevel.wrappedValue))
                    .disabled(!model.editable)
                    .popover(isPresented: $reference) {
                        VStack(alignment: .leading, spacing: 12) {
                            LabeledContent("Reference level", value: decibels(referenceLevel.wrappedValue))
                            Fader(value: faderBinding(referenceLevel), nudge: faderNudge(1))
                                .accessibilityLabel("Reference level")
                                .accessibilityValue(decibels(referenceLevel.wrappedValue))
                            Text("Reference jumps to this level. Press it again to return to where you were.")
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        .padding(16)
                        .frame(width: 290)
                    }
                }
                if showHistory { LevelHistory(history: model.meters.history, style: model.meters.style) }
                else { Spacer(minLength: 4) }
                meters
            }
            .padding(12)
            .frame(maxHeight: .infinity)
            .background(.regularMaterial, in: .rect(cornerRadius: 15))
        }
    }

    private var meters: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Output meter").font(.callout.weight(.semibold))
            HStack(spacing: 6) {
                ForEach(0..<2, id: \.self) { side in
                    VStack(spacing: 4) {
                        LevelMeter(channel: model.meters.outputs[(alt ? 2 : 0) + side], width: 22)
                        Text(side == 0 ? "L" : "R").font(.caption2).foregroundStyle(.secondary)
                    }
                    .frame(width: 22)
                }
                VStack(alignment: .leading) {
                    Text("0")
                    Spacer()
                    Text("−18")
                    Spacer()
                    Text("−60")
                }
                .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                .padding(.bottom, 14)
                Spacer()
                PeakReadout(average: model.meters.peak)
            }
            .frame(maxWidth: .infinity)
            .frame(height: 65)
            .accessibilityHidden(true)
        }
    }

    private func toggle(_ name: String, control: String, icon: String, tint: Color) -> some View {
        let on = model.flag(control)
        return Button { model.set(control, !on) } label: {
            VStack(spacing: 4) {
                Image(systemName: icon).font(.callout)
                Text(name).font(.caption2.weight(.semibold))
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, 3)
        }
        .buttonStyle(KeyStyle(on: on, tint: tint))
        .accessibilityLabel(name)
        .accessibilityAddTraits(on ? .isSelected : [])
        .disabled(!model.editable)
    }
}

private struct PeakReadout: View {
    @ObservedObject var average: PeakAverage
    @AppStorage(PeakAverage.key) private var seconds = 1.0

    var body: some View {
        VStack(alignment: .trailing, spacing: 0) {
            Text(average.level <= -60 ? "−∞" : "\(average.level)").font(.system(size: 30, weight: .medium).monospacedDigit())
            Text(seconds > 0 ? "dBFS average" : "dBFS now").font(.caption2).foregroundStyle(.secondary)
        }
    }
}
