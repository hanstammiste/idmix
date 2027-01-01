import AVFoundation
import Observation
import QuartzCore
import Synchronization

enum AnalysisTab: String, CaseIterable, Sendable {
    case meters = "Meters", total = "idlyser", vector = "Vector Scope", spectrum = "Spectroscope"
}

struct AnalysisSettings: Codable, Equatable, Sendable {
    enum Source: String, CaseIterable, Codable, Sendable {
        case loopback = "Loopback (in 11+12)", mic = "Mic 1+2"
        var first: Int { self == .loopback ? 10 : 0 }
    }

    enum Channel: String, CaseIterable, Codable, Sendable {
        case left = "Left", right = "Right", mid = "Mid", side = "Side"
        var index: UInt32 {
            switch self { case .left: 0; case .right: 1; case .mid: 2; case .side: 3 }
        }
    }

    enum Palette: String, CaseIterable, Codable, Sendable {
        case heat = "Blue–Red–Yellow–White", ice = "Ice", grayscale = "Grayscale"
        var index: UInt32 { switch self { case .heat: 0; case .ice: 1; case .grayscale: 2 } }
    }

    var source = Source.loopback
    var release = 1.0
    var decodeMS = false
    var xyMode = false
    var autoGain = true
    var agcRise = 5.0
    var phaseMeter = true
    var phaseIntegration = 0.5
    var channel = Channel.mid
    var reassign = false
    var fftSize = 8192
    var reference = 0.0
    var range = 80.0
    var curve = 1.0
    var palette = Palette.heat
    var speed = 120
    var low = 20
    var high = 20_000
    var grid = true
    var noteCursor = true
    var undoMonitor = true

    func frequencies(at sampleRate: Double) -> ClosedRange<Double> {
        let upper = min(sampleRate / 2, Double(high))
        return min(Double(low), upper / 2)...upper
    }

    func changesSpectrum(from old: Self) -> Bool {
        channel != old.channel || reassign != old.reassign || fftSize != old.fftSize ||
            low != old.low || high != old.high || speed != old.speed
    }
}

enum AnalysisStatus: Equatable, Sendable {
    case idle, connecting, live, needsPermission, denied, unavailable(String)
}

struct AnalysisConfiguration: Equatable, Sendable {
    var visible: Bool
    var demo: Bool
    var tab: AnalysisTab
    var settings: AnalysisSettings
    /// Linear gain applied to the input, to take the monitor level back out of Loopback.
    var gain: Float = 1
    var decodeMS: Bool { tab == .vector && settings.decodeMS }
    var phaseTime: Float { tab == .vector ? Float(settings.phaseIntegration) : 0.5 }
}

struct AnalysisSnapshot: @unchecked Sendable {
    var status = AnalysisStatus.connecting
    var rate = 48_000.0
    var levels = IdmixLevels()
    var dropped: UInt64 = 0
    var overLeft: UInt64 = 0
    var overRight: UInt64 = 0
    var revision = 0
}

@MainActor @Observable final class AnalysisSession {
    private(set) var status = AnalysisStatus.idle
    private(set) var rate = 48_000.0
    private(set) var levels = IdmixLevels()
    private(set) var dropped: UInt64 = 0
    private(set) var displayDropped: UInt64 = 0
    private(set) var overLeft: UInt64 = 0
    private(set) var overRight: UInt64 = 0
    private(set) var renderTick = 0
    @ObservationIgnored private var worker: AnalysisWorker?
    @ObservationIgnored private var uiTask: Task<Void, Never>?

    var presentation: AnalysisPresentation? { worker?.output }

    func configure(_ next: AnalysisConfiguration) {
        guard next.visible && next.tab != .meters else { stop(); return }
        if let worker, worker.config.withLock({ $0.demo }) == next.demo {
            worker.config.withLock { $0 = next }
            worker.wake.signal()
            return
        }
        stop()
        guard let output = AnalysisPresentation() else {
            status = .unavailable("The Metal analysis renderer could not be initialized.")
            return
        }
        let worker = AnalysisWorker(configuration: next, output: output)
        self.worker = worker
        status = .connecting
        worker.start()
        uiTask = Task { [weak self, weak worker] in
            while !Task.isCancelled, self != nil, let worker {
                let update = worker.output.summary.withLock { $0 }
                self?.update(update)
                self?.displayDropped = worker.output.scope.dropped.load(ordering: .relaxed)
                try? await Task.sleep(for: .milliseconds(100))
            }
        }
    }

    func resetLoudness() {
        guard let worker else { return }
        worker.resetLoudness.store(true, ordering: .releasing)
        worker.wake.signal()
    }

    func requestPermission() {
        guard status == .needsPermission else { return }
        Task { _ = await AVCaptureDevice.requestAccess(for: .audio) }
    }

    func stop() {
        uiTask?.cancel()
        uiTask = nil
        worker?.stop()
        worker = nil
        status = .idle
    }

    private func update(_ next: AnalysisSnapshot) {
        status = next.status
        rate = next.rate
        dropped = next.dropped
        overLeft = next.overLeft
        overRight = next.overRight
        if renderTick != next.revision {
            levels = next.levels
            renderTick = next.revision
        }
    }
}

private final class AnalysisWorker: @unchecked Sendable {
    let config: Mutex<AnalysisConfiguration>
    let output: AnalysisPresentation
    let wake = AnalysisWake()
    let resetLoudness = Atomic(false)
    private let stopping = Atomic(false)

    init(configuration: AnalysisConfiguration, output: AnalysisPresentation) {
        config = Mutex(configuration)
        self.output = output
    }

    func start() {
        let thread = Thread { [self] in run() }
        thread.name = "idmix audio analysis"
        thread.qualityOfService = .userInteractive
        thread.start()
    }

    func stop() {
        stopping.store(true, ordering: .releasing)
        wake.signal()
    }

    private func run() {
        var active = config.withLock { $0 }
        var capture: AnalysisCapture?
        var device: AnalysisDevice?
        var measurement: AnalysisMeasurement?
        var summary = AnalysisSnapshot()
        var previousDrops: UInt64 = 0
        var lastInput = CACurrentMediaTime()
        var nextProbe = 0.0
        let demo = active.demo ? AnalysisDemo() : nil

        func disconnect(_ status: AnalysisStatus) {
            if let input = capture {
                input.stop()
                capture = nil
                let ring = input.ring
                previousDrops &+= ring.dropped
                if let measurement {
                    _ = ring.consume { left, right, gaps, count in
                        measurement.process(left, right, gaps: gaps, frames: count, summary: &summary)
                    }
                }
            }
            device = nil
            measurement = nil
            summary.status = status
        }

        while !stopping.load(ordering: .acquiring) {
            autoreleasepool {
                let settings = config.withLock { $0 }
                let now = CACurrentMediaTime()
                if demo != nil {
                    if measurement == nil {
                        measurement = AnalysisMeasurement(rate: AnalysisDemo.rate, configuration: settings, output: output)
                    }
                } else {
                    if settings.settings.source != active.settings.source {
                        disconnect(.connecting)
                        nextProbe = 0
                    }
                    if now >= nextProbe || capture?.invalidated == true {
                        nextProbe = now + 0.5
                        switch AnalysisDevice.find() {
                        case .missing: disconnect(.unavailable("Connect an iD2 MK3 to analyse its inputs."))
                        case .ambiguous: disconnect(.unavailable("Connect just one iD2 MK3 to select its inputs."))
                        case .found(let found):
                            switch AVCaptureDevice.authorizationStatus(for: .audio) {
                            case .notDetermined: disconnect(.needsPermission)
                            case .authorized:
                                if device != found || capture?.invalidated == true || now - lastInput >= 1.5 {
                                    disconnect(.connecting)
                                    do {
                                        let input = try AnalysisCapture(device: found, first: settings.settings.source.first, wake: wake)
                                        try input.start()
                                        capture = input
                                        device = found
                                        measurement = AnalysisMeasurement(rate: input.sampleRate, configuration: settings, output: output)
                                        lastInput = now
                                    } catch {
                                        disconnect(.unavailable(error.localizedDescription))
                                    }
                                }
                            default: disconnect(.denied)
                            }
                        }
                    }
                }
                if let measurement {
                    measurement.configure(settings)
                    if resetLoudness.exchange(false, ordering: .acquiring) {
                        measurement.resetLoudness(summary: &summary)
                    }
                    if let demo {
                        demo.produce(now: now) { left, right, gaps, count in
                            measurement.process(left, right, gaps: gaps, frames: count, summary: &summary)
                        }
                    } else if let capture {
                        let count = capture.ring.consume { left, right, gaps, count in
                            measurement.process(left, right, gaps: gaps, frames: count, summary: &summary)
                        }
                        if count > 0 { lastInput = now }
                    }
                }
                active = settings
                summary.dropped = previousDrops &+ (capture?.ring.dropped ?? 0)
                output.summary.withLock { $0 = summary }
            }
            wake.wait(milliseconds: demo == nil ? 100 : 5)
        }
        disconnect(.idle)
    }
}

private final class AnalysisMeasurement {
    private let analyzer: OpaquePointer
    private let rate: Double
    private let output: AnalysisPresentation
    private var configuration: AnalysisConfiguration
    private var leftRun = 0, rightRun = 0
    private var sinceFFT = 0, warmed = 0, spectra = 0
    private var untilColumn: Double
    private var envelope = 1.0
    private let fft = UnsafeMutablePointer<Float>.allocate(capacity: AnalysisPresentation.rows)
    private let maximum = UnsafeMutablePointer<Float>.allocate(capacity: AnalysisPresentation.rows)
    private let decoded = StereoScratch(capacity: 4096)
    private let scaled = StereoScratch(capacity: 4096)

    init(rate: Double, configuration: AnalysisConfiguration, output: AnalysisPresentation) {
        self.rate = rate
        self.configuration = configuration
        self.output = output
        analyzer = idmix_analyzer_new(rate)
        untilColumn = rate / Double(configuration.settings.speed)
        fft.initialize(repeating: -200, count: AnalysisPresentation.rows)
        maximum.initialize(repeating: -200, count: AnalysisPresentation.rows)
        output.resetSpectrum()
        output.scope.reset()
        setAnalyzer()
    }

    deinit { idmix_analyzer_free(analyzer); fft.deallocate(); maximum.deallocate() }

    func configure(_ next: AnalysisConfiguration) {
        let old = configuration
        guard old != next else { return }
        configuration = next
        if next.tab != old.tab || next.settings.changesSpectrum(from: old.settings) {
            output.resetSpectrum()
            sinceFFT = 0
            spectra = 0
            untilColumn = rate / Double(next.settings.speed)
        }
        if next.tab != old.tab || next.decodeMS != old.decodeMS || next.settings.xyMode != old.settings.xyMode ||
            next.settings.autoGain != old.settings.autoGain {
            envelope = 1
            output.scope.reset()
        }
        if next.decodeMS != old.decodeMS {
            idmix_analyzer_reset(analyzer)
            warmed = 0
        }
        if next.phaseTime != old.phaseTime { setAnalyzer() }
    }

    func resetLoudness(summary: inout AnalysisSnapshot) {
        idmix_analyzer_reset_loudness(analyzer)
        idmix_analyzer_read(analyzer, &summary.levels)
        summary.revision &+= 1
    }

    private func setAnalyzer() {
        var settings = IdmixAnalyzerSettings(rms_seconds: 0.3, correlation_seconds: configuration.phaseTime,
            release_db_per_second: 20, hold_seconds: 2, rms_plus3: true)
        idmix_analyzer_set(analyzer, &settings)
    }

    private func clipping(_ value: Float, _ run: inout Int, _ total: inout UInt64) {
        // As DigiCheck counts it: 0x7FFF00 and up, so full-scale 16-bit material registers too.
        let full: Float = configuration.gain == 1 ? Float(0x7FFF00) / 8_388_608 : 0.999
        if value >= full || value <= -full {
            if run < 3 {
                run += 1
                if run == 3 { total &+= 1 }
            }
        } else { run = 0 }
    }

    func process(_ left: UnsafePointer<Float>, _ right: UnsafePointer<Float>, gaps: UnsafePointer<UInt8>,
                 frames: Int, summary: inout AnalysisSnapshot) {
        let gain = configuration.gain
        guard gain != 1 else { return measure(left, right, gaps: gaps, frames: frames, summary: &summary) }
        var start = 0
        while start < frames {
            let count = min(scaled.capacity, frames - start)
            for i in 0..<count {
                scaled.left[i] = left[start + i] * gain
                scaled.right[i] = right[start + i] * gain
            }
            measure(scaled.left, scaled.right, gaps: gaps + start, frames: count, summary: &summary)
            start += count
        }
    }

    private func measure(_ left: UnsafePointer<Float>, _ right: UnsafePointer<Float>, gaps: UnsafePointer<UInt8>,
                         frames: Int, summary: inout AnalysisSnapshot) {
        guard frames > 0 else { return }
        for i in 0..<frames {
            if gaps[i] != 0 { leftRun = 0; rightRun = 0 }
            clipping(left[i], &leftRun, &summary.overLeft)
            clipping(right[i], &rightRun, &summary.overRight)
        }
        if configuration.tab == .spectrum {
            processSpectrum(left, right, frames: frames)
        } else {
            let trace = configuration.tab == .vector ? configuration.settings : AnalysisSettings()
            var start = 0
            while start < frames {
                let count = min(decoded.capacity, frames - start)
                if configuration.decodeMS {
                    for i in 0..<count {
                        let m = left[start + i], s = right[start + i]
                        decoded.left[i] = (m + s) * 0.5
                        decoded.right[i] = (m - s) * 0.5
                    }
                    processStereo(decoded.left, decoded.right, count, trace: trace)
                } else { processStereo(left + start, right + start, count, trace: trace) }
                start += count
            }
            warmed = min(16_384, warmed + frames)
            idmix_analyzer_read(analyzer, &summary.levels)
        }
        summary.status = .live
        summary.rate = rate
        summary.revision &+= 1
    }

    private func processStereo(_ left: UnsafePointer<Float>, _ right: UnsafePointer<Float>, _ count: Int,
                               trace: AnalysisSettings) {
        idmix_analyzer_process(analyzer, left, right, count)
        var gain: Float = 1
        if trace.autoGain {
            var peak = 0.05
            for i in 0..<count {
                let l = Double(left[i]), r = Double(right[i])
                // The larger channel is what reaches the edge of the square (X/Y) or the diamond (M/S).
                peak = max(peak, abs(l), abs(r))
            }
            // Gain drops at once so nothing is drawn outside the plot, and rises over the AGC time.
            envelope = max(peak, envelope + (peak - envelope) * -expm1(-Double(count) / (rate * trace.agcRise)))
            gain = Float(1 / envelope)
        }
        output.scope.append(left, right, frames: count, xy: trace.xyMode, gain: gain)
    }

    private func processSpectrum(_ left: UnsafePointer<Float>, _ right: UnsafePointer<Float>, frames: Int) {
        let settings = configuration.settings
        let interval = rate / Double(settings.speed)
        let hop = min(settings.fftSize / 2, max(1, Int(interval)))
        let bounds = settings.frequencies(at: rate)
        var offset = 0
        while offset < frames {
            let count = min(frames - offset, hop - sinceFFT, max(1, Int(untilColumn.rounded(.up))))
            idmix_analyzer_process(analyzer, left + offset, right + offset, count)
            offset += count
            sinceFFT += count
            warmed = min(16_384, warmed + count)
            untilColumn -= Double(count)
            if sinceFFT == hop || untilColumn <= 0 {
                if warmed >= settings.fftSize {
                    idmix_analyzer_column(analyzer, settings.channel.index, settings.fftSize, settings.reassign,
                                          bounds.lowerBound, bounds.upperBound, fft, AnalysisPresentation.rows)
                    if spectra == 0 { maximum.update(from: fft, count: AnalysisPresentation.rows) }
                    else {
                        for i in 0..<AnalysisPresentation.rows { maximum[i] = max(maximum[i], fft[i]) }
                    }
                    spectra += 1
                }
                sinceFFT = 0
            }
            if untilColumn <= 0 {
                if spectra > 0 { output.appendSpectrum(maximum) }
                untilColumn += interval
                spectra = 0
            }
        }
    }
}

private final class StereoScratch {
    let capacity: Int
    let left: UnsafeMutablePointer<Float>
    let right: UnsafeMutablePointer<Float>

    init(capacity: Int) {
        self.capacity = capacity
        left = .allocate(capacity: capacity)
        right = .allocate(capacity: capacity)
        left.initialize(repeating: 0, count: capacity)
        right.initialize(repeating: 0, count: capacity)
    }

    deinit { left.deallocate(); right.deallocate() }
}

private final class AnalysisDemo {
    static let rate = 48_000.0
    private static let bass = [55.0, 55, 65.4, 49]
    private static let melody = [440.0, 523.3, 659.3, 880, 784, 659.3, 1046.5, 587.3]
    private static let pads = [220.0, 277.2, 329.6, 415.3]
    private let samples = StereoScratch(capacity: 4096)
    private let gaps = [UInt8](repeating: 0, count: 4096)
    private var index = 0
    private let start = CACurrentMediaTime()

    func produce(now: Double, _ body: (UnsafePointer<Float>, UnsafePointer<Float>, UnsafePointer<UInt8>, Int) -> Void) {
        let end = max(0, Int((now - start) * Self.rate))
        while index < end {
            let frames = min(end - index, samples.capacity)
            for i in 0..<frames {
                let time = Double(index + i) / Self.rate
                // A small loop (kick, bass, melody, pads, hats) so every analysis view has something to show.
                let beat = time.truncatingRemainder(dividingBy: 0.5)
                let step = Int(time / 0.25)
                let kick = 0.5 * exp(-9 * beat) * sin(2 * .pi * (48 * beat + 4 * (1 - exp(-30 * beat))))
                let bass = 0.16 * sin(2 * .pi * Self.bass[(step / 4) % Self.bass.count] * time)
                let note = Self.melody[step % Self.melody.count]
                let pluck = exp(-7 * time.truncatingRemainder(dividingBy: 0.25))
                let hat = exp(-45 * time.truncatingRemainder(dividingBy: 0.125)) * 0.13
                var left = kick + bass, right = kick + bass
                for partial in 1...14 {
                    let level = 0.13 * pluck / Double(partial)
                    left += level * sin(2 * .pi * note * Double(partial) * time)
                    right += level * sin(2 * .pi * note * Double(partial) * 1.004 * time)
                }
                for (k, pad) in Self.pads.enumerated() {
                    left += 0.05 * sin(2 * .pi * pad * time + sin(1.3 * time + Double(k)))
                    right += 0.05 * sin(2 * .pi * pad * 1.006 * time - sin(1.1 * time + Double(k)))
                }
                left += hat * Double.random(in: -1...1)
                right += hat * Double.random(in: -1...1)
                samples.left[i] = Float(0.95 * tanh(left))
                samples.right[i] = Float(0.95 * tanh(right))
            }
            gaps.withUnsafeBufferPointer { body(samples.left, samples.right, $0.baseAddress!, frames) }
            index += frames
        }
    }
}
