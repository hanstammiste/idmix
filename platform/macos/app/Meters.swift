import AppKit
import Combine
import SwiftUI

@MainActor final class MeterStyle: ObservableObject {
    struct Zones {
        var yellow = -18.0
        var red = -6.0
        var colors = [NSColor.systemGreen, .systemOrange, .systemRed]

        func apply(to gradient: CAGradientLayer, opacity: CGFloat = 1) {
            gradient.startPoint = CGPoint(x: 0.5, y: 0)
            gradient.endPoint = CGPoint(x: 0.5, y: 1)
            gradient.colors = colors.flatMap { color -> [CGColor] in
                let resolved = color.withAlphaComponent(opacity).cgColor
                return [resolved, resolved]
            }
            let yellow = NSNumber(value: (yellow + 60) / 60)
            let red = NSNumber(value: (red + 60) / 60)
            gradient.locations = [0, yellow, yellow, red, red, 1]
        }
    }

    @Published private(set) var zones = Zones()

    func loadPreference() {
        var saved = Zones()
        let defaults = IDMixModel.shared.defaults
        if let yellow = defaults.object(forKey: "meterYellow") as? Double,
           let red = defaults.object(forKey: "meterRed") as? Double,
           (-60...0).contains(yellow), (yellow...0).contains(red) {
            saved.yellow = yellow
            saved.red = red
        }
        for i in saved.colors.indices {
            if let rgb = defaults.array(forKey: "meterColor\(i)") as? [Double], rgb.count == 3,
               rgb.allSatisfy({ (0...1).contains($0) }) {
                saved.colors[i] = NSColor(srgbRed: rgb[0], green: rgb[1], blue: rgb[2], alpha: 1)
            }
        }
        zones = saved
    }

    func setThreshold(_ db: Double, red: Bool) {
        var next = zones
        if red { next.red = min(0, max(next.yellow, db)) }
        else { next.yellow = max(-60, min(next.red, db)) }
        zones = next
        let defaults = IDMixModel.shared.defaults
        defaults.set(next.yellow, forKey: "meterYellow")
        defaults.set(next.red, forKey: "meterRed")
    }

    func setColor(_ color: Color, index: Int) {
        guard let rgb = NSColor(color).usingColorSpace(.sRGB) else { return }
        zones.colors[index] = rgb
        IDMixModel.shared.defaults.set([rgb.redComponent, rgb.greenComponent, rgb.blueComponent], forKey: "meterColor\(index)")
    }
}

struct MeterSettings: View {
    @ObservedObject var style: MeterStyle

    var body: some View {
        Stepper(value: Binding { style.zones.yellow } set: { style.setThreshold($0, red: false) }, in: -60...style.zones.red, step: 1) {
            LabeledContent("Yellow from", value: "\(Int(style.zones.yellow)) dBFS")
        }
        Stepper(value: Binding { style.zones.red } set: { style.setThreshold($0, red: true) }, in: style.zones.yellow...0, step: 1) {
            LabeledContent("Red from", value: "\(Int(style.zones.red)) dBFS")
        }
        LabeledContent("Colours") {
            ForEach(0..<3, id: \.self) { i in
                ColorPicker(["Normal", "Hot", "Clipping"][i], selection: Binding {
                    Color(nsColor: style.zones.colors[i])
                } set: { style.setColor($0, index: i) }, supportsOpacity: false)
                .labelsHidden()
                .accessibilityLabel(["Normal", "Hot", "Clipping"][i])
            }
        }
    }
}

struct LevelMeter: View {
    let channel: MeterChannel
    var width: CGFloat = 5

    var body: some View {
        MeterLayers(channel: channel)
            .frame(width: width)
            .accessibilityHidden(true)
    }
}

private struct MeterLayers: NSViewRepresentable {
    let channel: MeterChannel

    func makeNSView(context: Context) -> LayerView { LayerView() }
    func updateNSView(_ view: LayerView, context: Context) { view.connect(channel) }

    final class LayerView: NSView {
        private let track = CAShapeLayer()
        private let active = CAGradientLayer()
        private let segments = CAShapeLayer()
        private let activeArea = CALayer()
        private weak var channel: MeterChannel?
        private var token: AnyCancellable?
        private var styleToken: AnyCancellable?
        private var zones = MeterStyle.Zones()
        private var lit = 0
        private var size = CGSize.zero

        override init(frame: NSRect) {
            super.init(frame: frame)
            wantsLayer = true
            layer?.addSublayer(track)
            layer?.addSublayer(activeArea)
            activeArea.addSublayer(active)
            active.mask = segments
            activeArea.anchorPoint = .zero
            activeArea.masksToBounds = true
            activeArea.actions = ["bounds": NSNull()]
            segments.fillColor = NSColor.white.cgColor
            styleToken = IDMixModel.shared.meters.style.$zones.sink { [weak self] zones in
                self?.zones = zones
                self?.applyColors()
            }
        }

        required init?(coder: NSCoder) { nil }

        func connect(_ channel: MeterChannel) {
            guard self.channel !== channel else { return }
            self.channel = channel
            token = channel.$lit.sink { [weak self] value in
                self?.lit = value
                self?.updateProgress()
            }
        }

        override func viewDidChangeEffectiveAppearance() {
            super.viewDidChangeEffectiveAppearance()
            applyColors()
        }

        override func layout() {
            super.layout()
            guard size != bounds.size else { return }
            size = bounds.size
            let count = MeterChannel.segments
            let step = bounds.height / CGFloat(count)
            let gap = min(1.5, step / 3)
            let shape = CGMutablePath()
            for i in 0..<count {
                let rect = CGRect(x: 0, y: CGFloat(i) * step, width: bounds.width, height: max(0, step - gap))
                shape.addRoundedRect(in: rect, cornerWidth: 1, cornerHeight: 1)
            }
            track.frame = bounds
            active.frame = bounds
            segments.frame = bounds
            track.path = shape
            segments.path = shape
            updateProgress()
        }

        private func applyColors() {
            effectiveAppearance.performAsCurrentDrawingAppearance {
                track.fillColor = NSColor.labelColor.withAlphaComponent(0.10).cgColor
                zones.apply(to: active)
            }
        }

        private func updateProgress() {
            activeArea.bounds = CGRect(x: 0, y: 0, width: size.width, height: size.height * CGFloat(lit) / CGFloat(MeterChannel.segments))
        }
    }
}
