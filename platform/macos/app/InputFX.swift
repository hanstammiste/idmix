import SwiftUI

struct InputFXPanel: View {
    /// Redraws on device changes; the plain model reference alone doesn't.
    @ObservedObject private var changes = IDMixModel.shared
    enum Section: String, CaseIterable { case compressor = "Compressor", eq = "Equalizer", phase = "Phase / polarity" }

    let input: InputControls
    @LocalState private var section = Section.compressor

    var body: some View {
        HStack(spacing: 16) {
            Picker("Order", selection: input.integer("DspOrder")) {
                Text("EQ, then compressor").tag(0)
                Text("Compressor, then EQ").tag(1)
            }
            .disabled(!input.dspAvailable)
            Toggle("Record FX", isOn: input.flag("RecordFx"))
                .help("Include input processing in the signal recorded by the computer")
                .disabled(!input.dspAvailable)
            Toggle("Input mute", isOn: input.flag("InMute"))
                .help("Mute the hardware input before all mixes")
        }
        .disabled(!input.model.editable)

        if !input.dspAvailable {
            Label("Input effects are unavailable above 96 kHz.", systemImage: "info.circle")
                .font(.callout).foregroundStyle(.secondary)
        }
        Picker("Processing section", selection: $section) {
            ForEach(Section.allCases.filter { $0 != .phase || input.microphone }, id: \.self) { item in
                Text(item.rawValue).tag(item)
            }
        }.pickerStyle(.segmented).labelsHidden()

        Group {
            switch section {
            case .compressor: CompressorPanel(input: input)
            case .eq:
                if let eq = input.model.eqInputs.first(where: { $0.input == input.index }) {
                    EqualizerPanel(input: input, eq: eq)
                }
            case .phase:
                if let phase = input.model.eqInputs.first(where: { $0.input == input.index })?.phase {
                    PhasePanel(input: input, phase: phase)
                }
            }
        }
        .disabled(!input.model.editable || !input.dspAvailable)
        // One height for all three sections, so the popover never moves when switching.
        .frame(height: 360, alignment: .top)
    }
}

private struct CompressorPanel: View {
    /// Redraws on device changes; the plain model reference alone doesn't.
    @ObservedObject private var changes = IDMixModel.shared
    let input: InputControls
    @LocalState private var drag: CompressorDrag?
    @GestureState private var dragging = false

    private struct CompressorDrag {
        let startThreshold: Double
        let startMakeup: Double
        var threshold: Double
        var makeup: Double
    }

    var body: some View {
        let mix = input.number("CompMix")
        let threshold = input.number("CompThreshold", default: -18)
        let makeup = input.number("CompMakeup")
        let ratio = input.number("CompRatio", default: 4)
        let current = CompressorCurve(threshold: drag?.threshold ?? threshold.wrappedValue,
                                      ratio: ratio.wrappedValue, makeup: drag?.makeup ?? makeup.wrappedValue,
                                      mix: mix.wrappedValue)
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Toggle("Compressor", isOn: Binding { current.mix > 0 } set: { on in
                    input.model.setCompressorEnabled(input.key("CompMix"), on: on)
                })
                .help("Turning the compressor on restores the mix from when you switched it off")
                Spacer()
                Picker("Ratio", selection: ratio) {
                    ForEach([2.0, 4, 8, 16], id: \.self) { value in Text("\(Int(value)):1").tag(value) }
                }
                .pickerStyle(.segmented)
                .fixedSize()
            }
            HStack(spacing: 14) {
            GeometryReader { proxy in
                CompressorGraph(curve: current, meter: input.model.meters.inputs[input.index])
                    .contentShape(.rect)
                    .gesture(DragGesture(minimumDistance: 2)
                        .updating($dragging) { _, active, _ in active = true }
                        .onChanged { gesture in
                            let plot = FXPlot(size: proxy.size, x: -60...0, y: -60...12)
                            var next = drag ?? CompressorDrag(startThreshold: threshold.wrappedValue, startMakeup: makeup.wrappedValue,
                                                              threshold: threshold.wrappedValue, makeup: makeup.wrappedValue)
                            let thresholdValue = (next.startThreshold + gesture.translation.width * 60 / plot.rect.width).clipped(to: -60...0).rounded(to: 0.5)
                            let makeupValue = (next.startMakeup - gesture.translation.height * 72 / plot.rect.height).clipped(to: 0...12).rounded(to: 0.5)
                            if next.threshold != thresholdValue { threshold.wrappedValue = thresholdValue }
                            if next.makeup != makeupValue { makeup.wrappedValue = makeupValue }
                            next.threshold = thresholdValue
                            next.makeup = makeupValue
                            drag = next
                        }
                        .onEnded { _ in drag = nil })
            }
            // The plot's margins make this frame a square grid.
            .frame(width: FXPlot.squareSize(height: 326).width, height: 326)
            .onChange(of: dragging) { _, active in if !active { drag = nil } }
            .help("Drag horizontally for threshold, or vertically for makeup gain")
            let percent = Binding { mix.wrappedValue * 100 } set: { mix.wrappedValue = $0 / 100 }
            VStack(spacing: 0) {
                Spacer(minLength: 0)
                HStack(alignment: .top) {
                    InputKnob("Threshold", value: threshold, range: -60...0, step: 0.5, format: "%.1f dB", size: 58)
                    InputKnob("Makeup", value: makeup, range: 0...12, step: 0.5, format: "%.1f dB", size: 58)
                    InputKnob("Mix", value: percent, range: 0...100, step: 1, format: "%.0f %%", size: 58)
                }
                Spacer(minLength: 0)
                HStack(alignment: .top) {
                    InputKnob("Attack", value: input.number("CompAttack", default: 10), range: 3.4...1000, step: 0.5, format: "%.1f ms", logarithmic: true, size: 58)
                    InputKnob("Release", value: input.number("CompRelease", default: 100), range: 3.4...10_000, step: 1, format: "%.0f ms", logarithmic: true, size: 58)
                }
                .padding(.horizontal, 30)
                Spacer(minLength: 0)
            }
            .frame(maxWidth: .infinity)
            .frame(height: 326)
            }
        }
    }
}

struct CompressorCurve {
    let threshold: Double
    let ratio: Double
    let makeup: Double
    let mix: Double

    func output(_ db: Double, blend: Double) -> Double {
        let wet = min(db, threshold) + max(db - threshold, 0) / max(ratio, 1) + makeup
        return 20 * log10(max(1e-9, (1 - blend) * pow(10, db / 20) + blend * pow(10, wet / 20)))
    }
}

private struct CompressorGraph: View {
    let curve: CompressorCurve
    let meter: MeterChannel

    var body: some View {
        GeometryReader { proxy in
            let plot = FXPlot(size: proxy.size, x: -60...0, y: -60...12)
            Canvas { context, _ in
                let grid = [-60.0, -48, -36, -24, -12, 0]
                plot.grid(context, x: grid.map { ($0, "\(Int($0))") }, y: (grid + [12]).map { ($0, "\(Int($0))") })
                context.stroke(Path { path in
                    path.move(to: plot.point(-60, -60)); path.addLine(to: plot.point(0, 0))
                }, with: .color(.secondary.opacity(0.55)), style: StrokeStyle(lineWidth: 1, dash: [4, 4]))
                plot.trace(context, count: 81, color: curve.mix > 0 ? .accentColor : .secondary) { index in
                    let db = -60 + Double(index) * 0.75
                    return plot.point(db, curve.output(db, blend: curve.mix > 0 ? curve.mix : 1))
                }
                let knee = plot.point(curve.threshold, curve.output(curve.threshold, blend: curve.mix > 0 ? curve.mix : 1))
                context.fill(Path(ellipseIn: CGRect(x: knee.x - 3.5, y: knee.y - 3.5, width: 7, height: 7)), with: .color(.primary))
            }
            CompressorDot(meter: meter, curve: curve, plot: plot)
        }
        .background(.primary.opacity(0.045), in: .rect(cornerRadius: 8))
        .accessibilityLabel("Compressor transfer curve: input and output level in decibels")
    }
}

private struct CompressorDot: View {
    @ObservedObject var meter: MeterChannel
    let curve: CompressorCurve
    let plot: FXPlot

    var body: some View {
        if meter.lit > 0 {
            let db = -60 + 60 * Double(meter.lit) / Double(MeterChannel.segments)
            Circle().fill(.green).frame(width: 7, height: 7)
                .position(plot.point(db, curve.output(db, blend: curve.mix)))
                .allowsHitTesting(false).accessibilityHidden(true)
        }
    }
}

private struct PhasePanel: View {
    /// Redraws on device changes; the plain model reference alone doesn't.
    @ObservedObject private var changes = IDMixModel.shared
    let input: InputControls
    let phase: EQInput.Phase

    var body: some View {
        HStack(alignment: .top, spacing: 14) {
                Canvas { context, size in
                    let limit: Double = phase.polarity ? 540 : 360
                    let plot = FXPlot(size: size, x: 0...1, y: -limit...0)
                    plot.grid(context, x: frequencyTicks, y: [-limit, -limit / 2, 0].map { ($0, "\(Int($0))°") })
                    if phase.enabled || phase.polarity {
                        var samples = [Double](repeating: 0, count: responsePoints)
                        idmix_phase_response(phase.enabled, phase.secondOrder, phase.degrees, phase.polarity, &samples)
                        plot.trace(context, count: responsePoints, color: .accentColor) { i in
                            plot.point(Double(i) / Double(responsePoints - 1), samples[i])
                        }
                    } else {
                        context.stroke(Path { path in
                            path.move(to: plot.point(0, 0)); path.addLine(to: plot.point(1, 0))
                        }, with: .color(.secondary), lineWidth: 2)
                    }
                }
                .frame(width: FXPlot.squareSize(height: 360).width, height: 360)
                .background(.primary.opacity(0.045), in: .rect(cornerRadius: 8))
                .accessibilityLabel("Phase response including polarity")
            VStack(alignment: .leading, spacing: 16) {
                Toggle("Variable phase", isOn: binding(\.enabled))
                Toggle("Invert polarity (180°)", isOn: binding(\.polarity))
                Picker("Filter order", selection: binding(\.secondOrder)) {
                    Text("First order").tag(false)
                    Text("Second order").tag(true)
                }
                .pickerStyle(.segmented).labelsHidden()
                Spacer(minLength: 0)
                InputKnob("Phase", value: binding(\.degrees), range: 0...180, step: 1, format: "%.0f°", editablePrecision: 0, size: 96)
                Spacer(minLength: 0)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .frame(height: 360)
        }
    }

    private func binding<Value>(_ field: WritableKeyPath<EQInput.Phase, Value>) -> Binding<Value> {
        Binding { phase[keyPath: field] } set: { value in
            var settings = input.model.eqInputs.first(where: { $0.input == input.index })?.phase ?? phase
            settings[keyPath: field] = value
            input.model.phase(input.index, settings: settings)
        }
    }
}
