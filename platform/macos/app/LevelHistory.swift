import AppKit
import Combine
import SwiftUI

@MainActor final class MeterHistory: ObservableObject {
    enum Source: String, CaseIterable {
        case mainOut = "Main out", main = "Main mix", a = "Mix A", b = "Mix B", phones = "Phones"

        func level(mixes: [Double], outputs: [Double]) -> Double? {
            let (levels, index) = switch self {
            case .mainOut: (outputs, 0)
            case .main: (mixes, 0)
            case .a: (mixes, 2)
            case .b: (mixes, 4)
            case .phones: (outputs, 4)
            }
            guard levels.indices.contains(index + 1) else { return nil }
            return max(levels[index], levels[index + 1])
        }
    }

    static let capacity = 300
    static let floor = -60.0
    static let shownKey = "showHistory"
    @Published private(set) var source = Source.mainOut
    let redraw = PassthroughSubject<Void, Never>()
    private(set) var count = 0
    private var samples = Array(repeating: (peak: 0.0, smooth: 0.0), count: capacity)
    private var next = 0
    private var power = 0.0
    private var lastLevel: Double?
    private var active = false

    func loadPreference() {
        source = IDMixModel.shared.defaults.string(forKey: "historySource").flatMap(Source.init(rawValue:)) ?? .mainOut
        clear()
    }

    func select(_ source: Source) {
        guard source != self.source else { return }
        self.source = source
        IDMixModel.shared.defaults.set(source.rawValue, forKey: "historySource")
        clear()
    }

    func setActive(_ active: Bool) {
        self.active = active
        if !active { clear() }
    }

    func clear() {
        let hadSamples = count > 0
        count = 0
        next = 0
        power = 0
        lastLevel = nil
        if hadSamples { redraw.send() }
    }

    func update(mixes: [Double], outputs: [Double]) {
        guard active, IDMixModel.shared.defaults.object(forKey: Self.shownKey) as? Bool ?? true else { return clear() }
        lastLevel = source.level(mixes: mixes, outputs: outputs)
        repeatSample()
    }

    func repeatSample() {
        guard active, let db = lastLevel else { return }
        let peak = db.isNaN ? Self.floor : min(0, max(Self.floor, db))
        let input = pow(10, peak / 10)
        power = count == 0 ? input : power + 0.18 * (input - power)
        samples[next] = (peak, 10 * log10(power))
        next = (next + 1) % Self.capacity
        count = min(count + 1, Self.capacity)
        // Keep all 25 samples per second, but render the scrolling trace at half rate.
        if count == 1 || next.isMultiple(of: 2) { redraw.send() }
    }

    func sample(_ index: Int) -> (peak: Double, smooth: Double) {
        samples[(next + Self.capacity - count + index) % Self.capacity]
    }
}

struct LevelHistory: View {
    @ObservedObject var history: MeterHistory
    let style: MeterStyle

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack {
                Text("Level history").font(.caption.weight(.semibold))
                Spacer(minLength: 4)
                Picker("Level history source", selection: Binding { history.source } set: { history.select($0) }) {
                    ForEach(MeterHistory.Source.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                }
                .labelsHidden().controlSize(.small).fixedSize()
            }
            HistoryPlot(history: history, style: style)
                .background {
                    Canvas { context, size in
                        let area = HistoryPlot.area(size)
                        var guides = Path()
                        var taken: [CGFloat] = []
                        for db in [0.0, MeterHistory.floor, -18, -36, -6, -48, -12, -24] {
                            let y = area.minY + area.height * db / MeterHistory.floor
                            guard taken.allSatisfy({ abs($0 - y) >= 12 }) else { continue }
                            taken.append(y)
                            guides.move(to: .init(x: area.minX, y: y))
                            guides.addLine(to: .init(x: area.maxX, y: y))
                            context.draw(Text(db.formatted(.number.precision(.fractionLength(0)))).font(.system(size: 8).monospacedDigit())
                                .foregroundStyle(.secondary), at: .init(x: area.minX - 3, y: min(size.height - 5, max(5, y))), anchor: .trailing)
                        }
                        context.stroke(guides, with: .color(.secondary.opacity(0.26)), lineWidth: 0.5)
                    }
                }
            .frame(minHeight: 44, maxHeight: .infinity)
            .accessibilityLabel("Last 12 seconds of level history in dBFS")
            .help("Last 12 seconds · Peak envelope and smoothed level · dBFS")
        }
    }
}

private struct HistoryPlot: NSViewRepresentable {
    let history: MeterHistory
    let style: MeterStyle

    static func area(_ size: CGSize) -> CGRect {
        CGRect(x: 24, y: 2, width: max(0, size.width - 27), height: max(0, size.height - 4))
    }

    func makeNSView(context: Context) -> PlotView { PlotView() }
    func updateNSView(_ view: PlotView, context: Context) { view.connect(history: history, style: style) }

    final class PlotView: NSView {
        private let envelope = CAGradientLayer()
        private let average = CAGradientLayer()
        private let peaks = CAShapeLayer()
        private let smooth = CAShapeLayer()
        private let clipping = CAShapeLayer()
        private weak var history: MeterHistory?
        private weak var style: MeterStyle?
        private var redrawToken: AnyCancellable?
        private var styleToken: AnyCancellable?
        private var zones = MeterStyle.Zones()
        private var area = CGRect.zero

        override init(frame: NSRect) {
            super.init(frame: frame)
            wantsLayer = true
            for gradient in [envelope, average] {
                gradient.actions = ["bounds": NSNull(), "position": NSNull(), "colors": NSNull(), "locations": NSNull()]
                layer?.addSublayer(gradient)
            }
            layer?.addSublayer(clipping)
            envelope.mask = peaks
            average.mask = smooth
            peaks.fillColor = NSColor.white.cgColor
            smooth.fillColor = nil
            smooth.strokeColor = NSColor.white.cgColor
            smooth.lineWidth = 1.15
            clipping.fillColor = nil
            clipping.lineWidth = 1.5
            for shape in [peaks, smooth, clipping] {
                shape.actions = ["bounds": NSNull(), "position": NSNull(), "path": NSNull(), "strokeColor": NSNull()]
            }
        }

        required init?(coder: NSCoder) { nil }

        func connect(history: MeterHistory, style: MeterStyle) {
            if self.history !== history {
                self.history = history
                redrawToken = history.redraw.sink { [weak self] in self?.updatePaths() }
                updatePaths()
            }
            if self.style !== style {
                self.style = style
                styleToken = style.$zones.sink { [weak self] zones in
                    self?.zones = zones
                    self?.applyColors()
                }
            }
        }

        override func viewDidChangeEffectiveAppearance() {
            super.viewDidChangeEffectiveAppearance()
            applyColors()
        }

        override func layout() {
            super.layout()
            let next = HistoryPlot.area(bounds.size)
            guard area != next else { return }
            area = next
            envelope.frame = area
            average.frame = area
            clipping.frame = area
            peaks.frame = envelope.bounds
            smooth.frame = average.bounds
            updatePaths()
        }

        private func applyColors() {
            effectiveAppearance.performAsCurrentDrawingAppearance {
                zones.apply(to: envelope, opacity: 0.28)
                zones.apply(to: average)
                clipping.strokeColor = zones.colors[2].cgColor
            }
        }

        private func updatePaths() {
            guard let history, history.count > 0, !area.isEmpty else {
                peaks.path = nil
                smooth.path = nil
                clipping.path = nil
                return
            }
            let count = history.count
            let step = area.width / CGFloat(MeterHistory.capacity - 1)
            func x(_ i: Int) -> CGFloat { step * CGFloat(MeterHistory.capacity - count + i) }
            func y(_ db: Double) -> CGFloat { area.height * (1 - db / MeterHistory.floor) }
            let peakPath = CGMutablePath(), smoothPath = CGMutablePath(), clipPath = CGMutablePath()
            peakPath.move(to: .init(x: x(0), y: 0))
            for i in 0..<count {
                let sample = history.sample(i)
                let point = CGPoint(x: x(i), y: y(sample.smooth))
                if i == 0 { smoothPath.move(to: point) } else { smoothPath.addLine(to: point) }
                peakPath.addLine(to: .init(x: point.x, y: y(sample.peak)))
                if sample.peak == 0 {
                    clipPath.move(to: .init(x: x(i - 1), y: area.height))
                    clipPath.addLine(to: .init(x: point.x, y: area.height))
                }
            }
            peakPath.addLine(to: .init(x: x(count - 1), y: 0))
            peakPath.closeSubpath()
            peaks.path = peakPath
            smooth.path = smoothPath
            clipping.path = clipPath
        }
    }
}
