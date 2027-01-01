import AppKit
import SwiftUI

let responsePoints = 161
let frequencyTicks = [(20.0, "20 Hz"), (100, "100"), (1000, "1k"), (10_000, "10k"), (20_000, "20k")]
    .map { (log10($0.0 / 20) / 3, $0.1) }

extension Double {
    func clipped(to range: ClosedRange<Double>) -> Double { min(max(self, range.lowerBound), range.upperBound) }
    func rounded(to step: Double) -> Double { (self / step).rounded() * step }
}

struct FXPlot {
    let rect: CGRect
    let x: ClosedRange<Double>
    let y: ClosedRange<Double>

    init(size: CGSize, x: ClosedRange<Double>, y: ClosedRange<Double>) {
        rect = CGRect(x: 22, y: 12, width: max(1, size.width - 66), height: max(1, size.height - 34))
        self.x = x; self.y = y
    }

    /// Frame of this height in which the grid, inside the margins above, is square.
    static func squareSize(height: CGFloat) -> CGSize { CGSize(width: height + 32, height: height) }

    func point(_ xValue: Double, _ yValue: Double) -> CGPoint {
        CGPoint(x: rect.minX + rect.width * (xValue - x.lowerBound) / (x.upperBound - x.lowerBound),
                y: rect.minY + rect.height * (y.upperBound - yValue) / (y.upperBound - y.lowerBound))
    }

    func grid(_ context: GraphicsContext, x ticksX: [(Double, String)], y ticksY: [(Double, String)]) {
        let mesh = Path { path in
            for (value, _) in ticksX {
                let px = point(value, 0).x
                path.move(to: CGPoint(x: px, y: rect.minY)); path.addLine(to: CGPoint(x: px, y: rect.maxY))
            }
            for (value, _) in ticksY {
                let py = point(0, value).y
                path.move(to: CGPoint(x: rect.minX, y: py)); path.addLine(to: CGPoint(x: rect.maxX, y: py))
            }
        }
        context.stroke(mesh, with: .color(.primary.opacity(0.13)), lineWidth: 1)
        for (value, label) in ticksX {
            context.draw(Text(label).font(.caption2.monospacedDigit()).foregroundStyle(.secondary),
                         at: CGPoint(x: point(value, 0).x, y: rect.maxY + 10))
        }
        for (value, label) in ticksY {
            context.draw(Text(label).font(.caption2.monospacedDigit()).foregroundStyle(.secondary),
                         at: CGPoint(x: rect.maxX + 6, y: point(0, value).y), anchor: .leading)
        }
    }

    func trace(_ context: GraphicsContext, count: Int, color: Color, width: CGFloat = 2, sample: (Int) -> CGPoint) {
        var clipped = context
        clipped.clip(to: Path(rect))
        let path = Path { path in
            path.move(to: sample(0))
            for i in 1..<count { path.addLine(to: sample(i)) }
        }
        clipped.stroke(path, with: .color(color), style: StrokeStyle(lineWidth: width, lineCap: .round, lineJoin: .round))
    }
}

struct EqualizerPanel: View {
    /// Redraws on device changes; the plain model reference alone doesn't.
    @ObservedObject private var changes = IDMixModel.shared
    let input: InputControls
    let eq: EQInput
    @LocalState private var selected = 0
    @LocalState private var displayRange = 12.0

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Toggle("Equalizer", isOn: Binding { eq.enabled } set: { input.model.eqOn(input.index, enabled: $0) })
                Spacer()
                if !eq.enabled { Text("Bypassed · edit to preview").foregroundStyle(.secondary).font(.caption) }
                Picker("Graph range", selection: $displayRange) {
                    ForEach([3.0, 6, 12], id: \.self) { Text("±\(Int($0)) dB").tag($0) }
                }.labelsHidden().fixedSize().help("Display range only; band gain reaches ±12 dB")
            }
            HStack(spacing: 10) {
                EqualizerGraph(eq: eq, selected: $selected, span: displayRange, edit: write, reset: reset)
                VStack {
                    InputKnob("Frequency", value: binding(\.freq), range: 20...20_000, step: 1, format: "%.0f Hz",
                              logarithmic: true, editablePrecision: 0, size: 40)
                    Spacer(minLength: 4)
                    InputKnob("Gain", value: binding(\.gainDb), range: -12...12, step: 0.1, format: "%+.1f dB",
                              editablePrecision: 1, size: 40)
                        .disabled(!eq.bands[selected].supportsGain)
                    Spacer(minLength: 4)
                    InputKnob("Q", value: binding(\.q), range: 0.5...12, step: 0.05, format: "%.2f",
                              logarithmic: true, editablePrecision: 2, size: 40)
                }
                .frame(width: 74)
            }
            // Takes whatever height the other rows leave.
            .frame(maxHeight: .infinity)
            Picker("Band", selection: $selected) {
                ForEach(eq.bands.indices, id: \.self) { i in
                    Text("\(i + 1) · \(eq.bands[i].enabled ? "On" : "Off")").tag(i)
                }
            }.pickerStyle(.segmented)
            HStack {
                Picker("Shape", selection: binding(\.kind)) {
                    ForEach(EQShape.allCases, id: \.self) { Text($0.label).tag($0.rawValue) }
                }.fixedSize()
                Spacer()
                Toggle("Enabled", isOn: binding(\.enabled)).accessibilityLabel("Enable band \(selected + 1)")
                Button("Reset Band") { reset(selected) }
            }
        }
    }

    private func binding<Value>(_ field: WritableKeyPath<EQInput.Band, Value>) -> Binding<Value> {
        Binding { eq.bands[selected][keyPath: field] } set: { value in
            var band = input.model.eqInputs.first(where: { $0.input == input.index })?.bands[selected] ?? eq.bands[selected]
            band[keyPath: field] = value
            write(selected, band)
        }
    }

    private func write(_ index: Int, _ band: EQInput.Band) {
        input.model.eqBand(input.index, band: index, settings: band)
    }

    private func reset(_ index: Int) { input.model.resetEQBand(input.index, band: index) }
}

private enum EQShape: Int, CaseIterable {
    case lowShelf = 5, bell = 8, highShelf = 7, highCut = 1, lowCut = 3

    var label: String {
        switch self {
        case .lowShelf: "Low shelf"
        case .bell: "Bell"
        case .highShelf: "High shelf"
        case .highCut: "High cut"
        case .lowCut: "Low cut"
        }
    }
}

private extension EQInput.Band {
    var supportsGain: Bool { kind != EQShape.highCut.rawValue && kind != EQShape.lowCut.rawValue }

    func node(in plot: FXPlot) -> CGPoint {
        let x = log10(freq.clipped(to: 20...20_000) / 20) / 3
        let y = (supportsGain ? gainDb : 0).clipped(to: plot.y)
        return plot.point(x, y)
    }
}

private struct EqualizerGraph: View {
    struct Drag {
        let index: Int
        var start: EQInput.Band
        var latest: EQInput.Band
        var offset = CGSize.zero
        var fine: Bool
        var q: Bool
    }

    let eq: EQInput
    @Binding var selected: Int
    let span: Double
    let edit: (Int, EQInput.Band) -> Void
    let reset: (Int) -> Void
    @GestureState private var dragging = false
    @LocalState private var drag: Drag?

    private let colors: [Color] = [.orange, .green, .blue, .purple]

    var body: some View {
        GeometryReader { proxy in
            let plot = FXPlot(size: proxy.size, x: 0...1, y: -span...span)
            Canvas { context, _ in
                plot.grid(context, x: frequencyTicks, y: [-span, -span / 2, 0, span / 2, span].map { ($0, "\($0.formatted(.number.sign(strategy: .always(includingZero: false))))") })
                var total = [Double](repeating: 0, count: responsePoints)
                var samples = total
                for i in eq.bands.indices {
                    let band = renderedBand(i)
                    guard band.enabled else { continue }
                    idmix_eq_response(UInt8(clamping: band.kind), band.freq, band.gainDb, band.q, &samples)
                    for j in total.indices { total[j] += samples[j] }
                    plot.trace(context, count: responsePoints, color: colors[i].opacity(i == selected ? 0.7 : 0.35), width: 1) { j in
                        plot.point(Double(j) / Double(responsePoints - 1), samples[j])
                    }
                }
                plot.trace(context, count: responsePoints, color: eq.enabled ? .primary : .secondary) { j in
                    plot.point(Double(j) / Double(responsePoints - 1), total[j])
                }
            }
            .contentShape(.rect)
            .onTapGesture(count: 2, coordinateSpace: .local) { location in
                guard plot.rect.contains(location), let next = eq.bands.firstIndex(where: { !$0.enabled }) else { return }
                let frequency = 20 * pow(1000, (location.x - plot.rect.minX) / plot.rect.width)
                selected = next
                edit(next, .init(kind: EQShape.bell.rawValue, freq: frequency.rounded(), gainDb: 0, q: 2, enabled: true))
            }
            .accessibilityHidden(true)
            ForEach(eq.bands.indices, id: \.self) { i in
                node(i, plot: plot).zIndex(i == selected ? 1 : 0)
            }
        }
        .background(.primary.opacity(0.045), in: .rect(cornerRadius: 8))
        .help("Drag a band to change frequency and gain. Shift: fine drag. Option or Control: adjust Q.")
        .onChange(of: dragging) { _, active in if !active { drag = nil } }
    }

    private func renderedBand(_ index: Int) -> EQInput.Band {
        if let drag, drag.index == index { return drag.latest }
        return eq.bands[index]
    }

    private func node(_ i: Int, plot: FXPlot) -> some View {
        let band = renderedBand(i)
        let ink = band.enabled ? colors[i] : .secondary
        return Text("\(i + 1)")
            .font(.caption.weight(.semibold).monospacedDigit())
            .foregroundStyle(.primary)
            .frame(width: 19, height: 19)
            .background(.regularMaterial, in: .circle)
            .overlay { Circle().strokeBorder(ink, lineWidth: i == selected ? 2 : 1) }
            .frame(width: 30, height: 30)
            .contentShape(.circle)
            .gesture(DragGesture(minimumDistance: 2, coordinateSpace: .global)
                .updating($dragging) { _, active, _ in active = true }
                .onChanged { gesture in change(i, translation: gesture.translation, plot: plot) }
                .onEnded { _ in drag = nil })
            .onTapGesture { selected = i }
            .highPriorityGesture(TapGesture(count: 2).onEnded { selected = i; reset(i) })
            .contextMenu {
                ForEach(EQShape.allCases, id: \.self) { shape in
                    Button(shape.label) { var next = band; next.kind = shape.rawValue; selected = i; edit(i, next) }
                }
                Divider()
                Button(band.enabled ? "Disable Band" : "Enable Band") { var next = band; next.enabled.toggle(); selected = i; edit(i, next) }
                Button("Reset Band") { selected = i; reset(i) }
            }
            .accessibilityHidden(true) // The band picker and knobs provide the same controls.
            .position(band.node(in: plot))
    }

    private func change(_ index: Int, translation: CGSize, plot: FXPlot) {
        let modifiers = NSEvent.modifierFlags
        let fine = modifiers.contains(.shift)
        let q = !modifiers.intersection([.option, .control]).isEmpty
        let band = eq.bands[index]
        var state = drag ?? Drag(index: index, start: band, latest: band, fine: fine, q: q)
        if state.fine != fine || state.q != q {
            state.start = state.latest
            state.offset = translation
            state.fine = fine
            state.q = q
        }
        let scale = fine ? 0.15 : 1.0
        let dx = Double(translation.width - state.offset.width) * scale
        let dy = Double(translation.height - state.offset.height) * scale
        var next = state.start
        if q {
            if dy != 0 { next.q = (next.q * pow(2, -dy / 60)).clipped(to: 0.5...12).rounded(to: 0.05) }
        } else {
            if dx != 0 { next.freq = (next.freq * pow(1000, dx / plot.rect.width)).clipped(to: 20...20_000).rounded() }
            if dy != 0 && next.supportsGain {
                next.gainDb = (next.gainDb + (-dy * 2 * span / plot.rect.height).rounded(to: fine ? 0.1 : 0.5)).clipped(to: -12...12)
            }
        }
        selected = index
        if next != state.latest { edit(index, next) }
        state.latest = next
        drag = state
    }
}
