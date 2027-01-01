import SwiftUI

private let gridInk = Color.white.opacity(0.23)
private let axisInk = Color.white.opacity(0.76)
private let plotBackground = Color(white: 0.035)

private func axis(_ ctx: GraphicsContext, _ text: String, _ x: CGFloat, _ y: CGFloat, anchor: UnitPoint = .center) {
    ctx.draw(Text(verbatim: text).font(.system(size: 10, design: .monospaced)).foregroundStyle(axisInk),
             at: CGPoint(x: x, y: y), anchor: anchor)
}

private func line(_ ctx: GraphicsContext, from a: CGPoint, to b: CGPoint, color: Color = gridInk) {
    var path = Path()
    path.move(to: a); path.addLine(to: b)
    ctx.stroke(path, with: .color(color), lineWidth: 0.7)
}

private func fill(_ ctx: GraphicsContext, _ rect: CGRect, _ color: Color) {
    ctx.fill(Path(rect), with: .color(color))
}

struct AnalysisVectorPlot: View {
    let presentation: AnalysisPresentation
    let settings: AnalysisSettings
    let ticker: Int

    var body: some View {
        AnalysisMetalPlot(presentation: presentation, kind: .scope, settings: settings, ticker: ticker)
            .overlay {
                Canvas { ctx, size in
                    let center = CGPoint(x: size.width / 2, y: size.height / 2)
                    let radius = max(1, min(size.width, size.height) / 2 - 2)
                    func point(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
                        CGPoint(x: center.x + x * radius, y: center.y - y * radius)
                    }
                    line(ctx, from: point(-1, 0), to: point(1, 0))
                    line(ctx, from: point(0, -1), to: point(0, 1))
                    var frame = Path()
                    frame.addLines(settings.xyMode ? [point(-1, 1), point(1, 1), point(1, -1), point(-1, -1)] :
                        [point(0, 1), point(1, 0), point(0, -1), point(-1, 0)])
                    frame.closeSubpath()
                    ctx.stroke(frame, with: .color(gridInk), lineWidth: 0.8)
                    line(ctx, from: point(-0.65, -0.65), to: point(0.65, 0.65), color: gridInk.opacity(0.6))
                    line(ctx, from: point(-0.65, 0.65), to: point(0.65, -0.65), color: gridInk.opacity(0.6))
                    axis(ctx, settings.xyMode ? "L" : "M", center.x + 12, center.y - radius + 8)
                    axis(ctx, settings.xyMode ? "R" : "S", center.x + radius - 8, center.y - 12)
                }.allowsHitTesting(false)
            }
            .clipShape(.rect(cornerRadius: 5))
            // A square box, so the diamond reaches all four sides without being stretched.
            .aspectRatio(1, contentMode: .fit)
            .frame(maxWidth: .infinity)
            .accessibilityLabel(settings.xyMode ? "Left and right vector scope" : "Mid and side vector scope")
    }
}

private let bandCenters: [Double] = [20, 25, 31.5, 40, 50, 63, 80, 100, 125, 160, 200, 250, 315, 400, 500, 630, 800,
    1000, 1250, 1600, 2000, 2500, 3150, 4000, 5000, 6300, 8000, 10000, 12500, 16000, 20000, 25400, 32000, 40000, 51000, 64000]

private struct AnalysisBarPlot: View {
    let presentation: AnalysisPresentation
    let ticker: Int
    let rate: Double?

    var body: some View {
        let count = rate.map { sampleRate in bandCenters.prefix { $0 <= sampleRate / 2 }.count }
        let left: CGFloat = count == nil ? 30 : 35
        let right: CGFloat = count == nil ? 6 : 9
        AnalysisMetalPlot(presentation: presentation, kind: count.map(AnalysisMetalPlot.Kind.bands) ?? .levels, ticker: ticker)
            .padding(EdgeInsets(top: 10, leading: left, bottom: 21, trailing: right))
            .background(plotBackground, in: .rect(cornerRadius: 5))
            .overlay {
                Canvas { ctx, size in
                    let rect = CGRect(x: left, y: 10, width: size.width - left - right, height: size.height - 31)
                    let floor = count == nil ? -60 : -50
                    for db in stride(from: 0, through: floor, by: count == nil ? -15 : -10) {
                        let y = rect.minY + CGFloat(db) / CGFloat(floor) * rect.height
                        line(ctx, from: CGPoint(x: rect.minX, y: y), to: CGPoint(x: rect.maxX, y: y))
                        axis(ctx, "\(db)", rect.minX - 5, y, anchor: .trailing)
                    }
                    assert(bandCenters.count == IDMIX_BANDS)
                    if let count, count > 0 {
                        let width = rect.width / CGFloat(count)
                        for i in stride(from: 0, to: count, by: 7) {
                            let cx = rect.minX + (CGFloat(i) + 0.5) * width
                            line(ctx, from: CGPoint(x: cx, y: rect.minY), to: CGPoint(x: cx, y: rect.maxY))
                            axis(ctx, frequencyText(bandCenters[i]), cx, rect.maxY + 11)
                        }
                    } else if count == nil {
                        for (i, label) in ["RMS", "L", "R", "RMS"].enumerated() {
                            axis(ctx, label, rect.minX + (CGFloat(i) + 0.5) * rect.width / 4, rect.maxY + 11)
                        }
                    }
                }.allowsHitTesting(false)
            }
            .accessibilityHidden(rate == nil)
            .accessibilityLabel("One-third-octave spectrum, 0 to minus 50 decibels")
    }
}

struct AnalysisPhaseMeter: View {
    let presentation: AnalysisPresentation
    let correlation: Float
    let ticker: Int

    var body: some View {
        AnalysisMetalPlot(presentation: presentation, kind: .phase, ticker: ticker)
            .padding(EdgeInsets(top: 6, leading: 14, bottom: 20, trailing: 14))
            .frame(height: 34)
            .background(plotBackground, in: .rect(cornerRadius: 5))
            .overlay {
                Canvas { ctx, size in
                    for (value, x) in [("−1", CGFloat(14)), ("0", size.width / 2), ("+1", size.width - 14)] {
                        line(ctx, from: CGPoint(x: x, y: 5), to: CGPoint(x: x, y: 17), color: axisInk)
                        axis(ctx, value, x, 25)
                    }
                }.allowsHitTesting(false)
            }
            .accessibilityLabel("Stereo correlation")
            .accessibilityValue(correlation.formatted(.number.precision(.fractionLength(3))))
    }
}

struct AnalysisOverview: View {
    let session: AnalysisSession
    let presentation: AnalysisPresentation

    var body: some View {
        let levels = session.levels
        let ticker = session.renderTick
        // The spectrum reads best wide, so it gets the top row to itself. Below it: scope, bars, numbers.
        GeometryReader { proxy in
            // The scope is a square as tall as the bottom row, which grows with the window while the rest fits.
            // The number column scales with that row, so it fills it instead of leaving a gap below.
            let row = max(Self.row, min(proxy.size.height * 0.48, (proxy.size.width - Self.bars - 16) / (1 + Self.side / Self.column)))
            // The number column's natural height is `column`; it is scaled to exactly fill the row.
            let scale = row / Self.column
            VStack(spacing: 8) {
                AnalysisBarPlot(presentation: presentation, ticker: ticker, rate: session.rate)
                HStack(alignment: .top, spacing: 8) {
                    // The stereo meter belongs under the scope it describes.
                    VStack(spacing: 5) {
                        AnalysisVectorPlot(presentation: presentation, settings: AnalysisSettings(), ticker: ticker)
                        AnalysisPhaseMeter(presentation: presentation, correlation: levels.correlation, ticker: ticker)
                    }
                    .frame(width: row - 39)
                    AnalysisBarPlot(presentation: presentation, ticker: ticker, rate: nil)
                    VStack(spacing: Self.numberSpacing * scale) {
                        HStack(spacing: 5) { number("Peak L", levels.peak_hold.0, scale: scale); number("Peak R", levels.peak_hold.1, scale: scale) }
                        HStack(spacing: 5) {
                            truePeak("True peak L", levels.true_peak.0, scale: scale)
                            truePeak("True peak R", levels.true_peak.1, scale: scale)
                        }
                        .frame(height: Self.truePeakRow * scale)
                        HStack(spacing: 5) { number("RMS L", levels.rms.0, scale: scale); number("RMS R", levels.rms.1, scale: scale) }
                        number("Stereo correlation", levels.correlation, digits: 3, unit: "", scale: scale)
                        Spacer(minLength: 0)
                        HStack {
                            Text("Loudness (LUFS)").font(.system(size: 10 * scale)).foregroundStyle(.secondary)
                            Spacer()
                            Button("Reset") { session.resetLoudness() }
                                .controlSize(scale > 1.25 ? .regular : .small)
                                .help("Reset integrated loudness and true peak")
                                .accessibilityLabel("Reset integrated loudness and true peak")
                        }
                        HStack(spacing: 5) {
                            loudness("M", "Momentary loudness", levels.lufs_momentary, scale: scale)
                            loudness("S", "Short-term loudness", levels.lufs_short_term, scale: scale)
                            loudness("I", "Integrated loudness", levels.lufs_integrated, scale: scale)
                        }
                    }
                    .frame(width: Self.side * scale)
                }
                .frame(height: row)
            }
        }
    }

    private static let truePeakRow: CGFloat = 41
    private static let numberSpacing: CGFloat = 5
    static let minimumWindowHeight: CGFloat = 600 + truePeakRow + numberSpacing
    /// Height the number column needs, and the narrowest the level bars may be.
    private static let row: CGFloat = 280 + truePeakRow + numberSpacing
    private static let column: CGFloat = 247
    private static let bars: CGFloat = 130
    private static let side: CGFloat = 200

    private func loudness(_ label: String, _ name: String, _ value: Float, scale: CGFloat) -> some View {
        let available = value > -200
        let display = available ? value.formatted(.number.precision(.fractionLength(1))) : "—"
        return number(label, display: display, scale: scale)
            .accessibilityLabel(name)
            .accessibilityValue(available ? "\(display) LUFS" : "Unavailable")
            .help(name)
    }

    private func truePeak(_ label: String, _ value: Float, scale: CGFloat) -> some View {
        let display = value > -200 ? value.formatted(.number.precision(.fractionLength(2))) + " dBTP" : "—"
        return number(label, display: display, color: value > -1 ? .orange : .primary, scale: scale)
    }

    private func number(_ label: String, _ value: Float, digits: Int = 2, unit: String = " dB", scale: CGFloat) -> some View {
        number(label, display: value.formatted(.number.precision(.fractionLength(digits))) + unit, scale: scale)
    }

    private func number(_ label: String, display: String, color: Color = .primary, scale: CGFloat) -> some View {
        VStack(spacing: 2 * scale) {
            Text(label).font(.system(size: 10 * scale)).foregroundStyle(.secondary)
            Text(display)
                .font(.system(size: 12 * scale, design: .monospaced))
                .foregroundStyle(color)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 5 * scale)
        .background(.quaternary.opacity(0.55), in: .rect(cornerRadius: 5))
        .accessibilityElement(children: .combine)
    }
}

private func frequencyText(_ hz: Double) -> String {
    let digits = FloatingPointFormatStyle<Double>.number.precision(.fractionLength(0...2))
    return hz >= 1000 ? (hz / 1000).formatted(digits) + "k" : hz.formatted(digits)
}

struct AnalysisSpectrumPlot: View {
    let presentation: AnalysisPresentation
    let rate: Double
    let ticker: Int
    let settings: AnalysisSettings
    @LocalState private var cursor: CGPoint?

    var body: some View {
        let frequencies = settings.frequencies(at: rate)
        AnalysisMetalPlot(presentation: presentation, kind: .spectrum, settings: settings, ticker: ticker)
            .padding(EdgeInsets(top: 10, leading: 48, bottom: 20, trailing: 65))
            .background(plotBackground, in: .rect(cornerRadius: 5))
            .overlay {
                Canvas { ctx, size in
                    let rect = CGRect(x: 48, y: 10, width: max(1, size.width - 113), height: max(1, size.height - 30))
                    drawOverlay(ctx, rect: rect, frequencies: frequencies)
                }.allowsHitTesting(false)
            }
            .onContinuousHover { phase in
                if settings.noteCursor, case .active(let point) = phase { cursor = point } else { cursor = nil }
            }
            .accessibilityLabel("Time-frequency plot, \(frequencyText(frequencies.lowerBound)) to \(frequencyText(frequencies.upperBound)) hertz")
    }

    private func drawOverlay(_ ctx: GraphicsContext, rect: CGRect, frequencies: ClosedRange<Double>) {
        let low = frequencies.lowerBound, high = frequencies.upperBound
        let logSpan = log(high / low)
        if settings.grid {
            for quarter in 1...3 {
                let x = rect.minX + rect.width * CGFloat(quarter) / 4
                line(ctx, from: CGPoint(x: x, y: rect.minY), to: CGPoint(x: x, y: rect.maxY))
            }
        }
        let ticks: [Double] = [20, 50, 100, 200, 500, 1000, 2000, 5000, 10000, 20000, 40000, 80000]
        var previous: CGFloat = rect.maxY + 16
        for hz in ticks where frequencies.contains(hz) {
            let y = rect.maxY - log(hz / low) / logSpan * rect.height
            if settings.grid { line(ctx, from: CGPoint(x: rect.minX, y: y), to: CGPoint(x: rect.maxX, y: y)) }
            if previous - y >= 13 {
                axis(ctx, frequencyText(hz), rect.minX - 6, y, anchor: .trailing)
                previous = y
            }
        }
        axis(ctx, "Hz", rect.minX - 6, rect.maxY + 11, anchor: .trailing)
        axis(ctx, "−\(Int((Double(AnalysisPresentation.width) / Double(settings.speed)).rounded())) s", rect.minX, rect.maxY + 11, anchor: .leading)
        axis(ctx, "Now", rect.maxX, rect.maxY + 11, anchor: .trailing)
        let keyX = rect.maxX + 9
        for i in 0..<64 {
            let fraction = Double(i) / 63
            let level = pow(1 - fraction, settings.curve)
            fill(ctx, CGRect(x: keyX, y: rect.minY + Double(i) / 64 * rect.height,
                             width: 10, height: rect.height / 64 + 0.5), Self.color(level, palette: settings.palette))
        }
        for fraction in [0.0, 0.5, 1.0] {
            let db = Int(settings.reference - fraction * settings.range)
            axis(ctx, "\(db) dB", keyX + 14, rect.minY + fraction * rect.height, anchor: .leading)
        }
        if settings.noteCursor, let cursor, rect.contains(cursor) {
            line(ctx, from: CGPoint(x: rect.minX, y: cursor.y), to: CGPoint(x: rect.maxX, y: cursor.y), color: axisInk)
            let hz = low * exp((rect.maxY - cursor.y) / rect.height * logSpan)
            let y = cursor.y < rect.minY + 22 ? cursor.y + 13 : cursor.y - 13
            let label = CGRect(x: min(cursor.x + 5, rect.maxX - 128), y: y - 9, width: 128, height: 18)
            fill(ctx, label, plotBackground)
            axis(ctx, Self.note(hz), label.midX, y)
        }
    }

    private static func color(_ level: Double, palette: AnalysisSettings.Palette) -> Color {
        func ramp(_ low: Double, _ high: Double) -> Double { min(1, max(0, (level - low) / (high - low))) }
        return switch palette {
        case .heat:
            Color(red: ramp(0.27, 0.58), green: ramp(0.57, 0.84), blue: ramp(0, 0.27) * (1 - ramp(0.27, 0.57)) + ramp(0.84, 1))
        case .ice: Color(red: ramp(0.62, 1), green: ramp(0.14, 0.85), blue: ramp(0, 0.58))
        case .grayscale: Color(white: level)
        }
    }

    private static func note(_ hz: Double) -> String {
        let midi = Int((69 + 12 * log2(hz / 440)).rounded())
        let notes = ["C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B"]
        let octave = Int(floor(Double(midi) / 12)) - 1
        return "\(notes[(midi % 12 + 12) % 12])\(octave) · \(hz.formatted(.number.precision(.fractionLength(1)))) Hz"
    }
}
