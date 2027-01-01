import MetalKit
import SwiftUI
import Synchronization

final class AnalysisVertexRing: @unchecked Sendable {
    static let capacity = 524_288
    let buffer: MTLBuffer
    private let points: UnsafeMutablePointer<SIMD2<Float>>
    let written = Atomic(0)
    let submitted = Atomic(0)
    let consumed = Atomic(0)
    let clearedAt = Atomic(0)
    let dropped = Atomic(UInt64(0))

    init?(device: MTLDevice) {
        guard let buffer = device.makeBuffer(length: Self.capacity * MemoryLayout<SIMD2<Float>>.stride,
                                              options: .storageModeShared) else { return nil }
        self.buffer = buffer
        points = buffer.contents().bindMemory(to: SIMD2<Float>.self, capacity: Self.capacity)
    }

    func reset() { clearedAt.store(written.load(ordering: .relaxed), ordering: .releasing) }

    func complete(through cursor: Int) {
        var previous = consumed.load(ordering: .relaxed)
        while previous < cursor {
            let result = consumed.compareExchange(expected: previous, desired: cursor, ordering: .releasing)
            if result.exchanged { break }
            previous = result.original
        }
    }

    func append(_ left: UnsafePointer<Float>, _ right: UnsafePointer<Float>, frames: Int, xy: Bool, gain: Float) {
        let write = written.load(ordering: .relaxed)
        let count = min(frames, Self.capacity - (write - consumed.load(ordering: .acquiring)))
        let mask = Self.capacity - 1
        for i in 0..<count {
            let l = left[i].isFinite ? left[i] : 0, r = right[i].isFinite ? right[i] : 0
            points[(write + i) & mask] = (xy ? SIMD2(r, l) : SIMD2(l - r, l + r) * 0.5) * gain
        }
        written.store(write + count, ordering: .releasing)
        if count < frames { dropped.wrappingAdd(UInt64(frames - count), ordering: .relaxed) }
    }
}

final class AnalysisPresentation: @unchecked Sendable {
    static let width = 2048
    static let rows = 1024
    let graphics: AnalysisGraphics
    let summary = Mutex(AnalysisSnapshot())
    let scope: AnalysisVertexRing
    private let history = Mutex(History())

    struct History {
        var values = [Float](repeating: -200, count: AnalysisPresentation.width * AnalysisPresentation.rows)
        var generation = 0
        var end = 0
    }

    init?() {
        guard let graphics = AnalysisGraphics.shared, let scope = AnalysisVertexRing(device: graphics.device) else { return nil }
        self.graphics = graphics
        self.scope = scope
    }

    func resetSpectrum() {
        history.withLock { state in
            state.end = 0
            state.generation &+= 1
        }
    }

    func appendSpectrum(_ values: UnsafePointer<Float>) {
        history.withLock { state in
            let start = (state.end & (Self.width - 1)) * Self.rows
            state.values.withUnsafeMutableBufferPointer { ($0.baseAddress! + start).update(from: values, count: Self.rows) }
            state.end += 1
        }
    }

    func spectrumChanged(since generation: Int, end: Int) -> Bool {
        history.withLock { $0.generation != generation || $0.end != end }
    }

    // Copy only rows the display has not uploaded, leaving the rest of the texture on the GPU.
    func copySpectrum(to staging: MTLBuffer, generation: Int, end: Int) -> (generation: Int, start: Int, end: Int) {
        history.withLock { state in
            let start = max(state.end - Self.width, generation == state.generation ? end : 0)
            let stride = Self.rows * MemoryLayout<Float>.stride
            let target = staging.contents()
            state.values.withUnsafeBytes { source in
                var cursor = start
                while cursor < state.end {
                    let row = cursor & (Self.width - 1)
                    let amount = min(state.end - cursor, Self.width - row)
                    (target + row * stride).copyMemory(from: source.baseAddress! + row * stride, byteCount: amount * stride)
                    cursor += amount
                }
            }
            return (state.generation, start, state.end)
        }
    }
}

final class AnalysisGraphics: @unchecked Sendable {
    static let shared = AnalysisGraphics()
    let device: MTLDevice
    let queue: MTLCommandQueue
    let fade: MTLRenderPipelineState
    let trace: MTLRenderPipelineState
    let glow: MTLRenderPipelineState
    let spectrum: MTLRenderPipelineState
    let meter: MTLRenderPipelineState

    private init?() {
        guard let device = MTLCreateSystemDefaultDevice(), let queue = device.makeCommandQueue() else { return nil }
        self.device = device
        self.queue = queue
        do {
            let library = try device.makeLibrary(source: Self.shader, options: nil)
            func pipeline(_ vertex: String, _ fragment: String, format: MTLPixelFormat = .bgra8Unorm,
                          blend: Bool = false) throws -> MTLRenderPipelineState {
                let desc = MTLRenderPipelineDescriptor()
                desc.vertexFunction = library.makeFunction(name: vertex)
                desc.fragmentFunction = library.makeFunction(name: fragment)
                let color = desc.colorAttachments[0]!
                color.pixelFormat = format
                color.isBlendingEnabled = blend
                if blend {
                    color.sourceRGBBlendFactor = .one
                    color.destinationRGBBlendFactor = .one
                    color.rgbBlendOperation = .max
                }
                return try device.makeRenderPipelineState(descriptor: desc)
            }
            fade = try pipeline("fullscreen", "fade", format: .r16Float)
            trace = try pipeline("trace", "ink", format: .r16Float, blend: true)
            glow = try pipeline("fullscreen", "glow")
            spectrum = try pipeline("fullscreen", "spectrogram")
            meter = try pipeline("fullscreen", "meter")
        } catch { return nil }
    }

    private static let shader = """
        #include <metal_stdlib>
        using namespace metal;
        struct Quad { float4 position [[position]]; float2 uv; };
        vertex Quad fullscreen(uint id [[vertex_id]]) {
            const float2 uv = float2((id << 1) & 2, id & 2);
            return {float4(uv.x*2-1, 1-uv.y*2, 0, 1), uv};
        }
        vertex float4 trace(uint id [[vertex_id]], const device float2 *points [[buffer(0)]],
                            constant uint &start [[buffer(1)]], constant float2 &scale [[buffer(2)]]) {
            return float4(points[(start + id) & 524287] * scale, 0, 1);
        }
        fragment half4 ink() { return half4(1, 0, 0, 1); }
        fragment half4 fade(Quad q [[stage_in]], texture2d<half> last [[texture(0)]],
                            constant float &decay [[buffer(0)]]) {
            constexpr sampler sample(coord::normalized, filter::nearest);
            return half4(last.sample(sample, q.uv).r * half(decay), 0, 0, 1);
        }
        fragment half4 glow(Quad q [[stage_in]], texture2d<half> image [[texture(0)]]) {
            constexpr sampler sample(coord::normalized, filter::nearest);
            return half4(mix(half3(0.035), half3(0.22, 0.92, 0.98), image.sample(sample, q.uv).r), 1);
        }
        float ramp(float value, float lo, float hi) { return clamp((value-lo)/(hi-lo), 0.0f, 1.0f); }
        fragment half4 spectrogram(Quad q [[stage_in]], texture2d<float, access::read> image [[texture(0)]],
                                   constant uint4 &state [[buffer(0)]], constant float4 &style [[buffer(1)]]) {
            uint age = min(2047u, uint((1-clamp(q.uv.x, 0.0f, 1.0f))*2048));
            if (age >= state.y) return half4(0.035, 0.035, 0.035, 1);
            uint column = (state.x - 1 - age) & 2047;
            uint row = uint(clamp((1-q.uv.y)*1023 + 0.5f, 0.0f, 1023.0f));
            float db = image.read(uint2(row, column)).r;
            float v = pow(clamp(1+(db-style.x)/style.y, 0.0f, 1.0f), style.z);
            half3 ink = half3(v);
            if (state.z == 0) ink = half3(ramp(v, 0.27, 0.58), ramp(v, 0.57, 0.84),
                ramp(v, 0.0, 0.27)*(1-ramp(v, 0.27, 0.57))+ramp(v, 0.84, 1.0));
            if (state.z == 1) ink = half3(ramp(v, 0.62, 1.0), ramp(v, 0.14, 0.85), ramp(v, 0.0, 0.58));
            return half4(ink, 1);
        }
        struct Levels {
            float peak[2], hold[2], rms[2], correlation, bands[36], bandHold[36];
            float lufsMomentary, lufsShortTerm, lufsIntegrated;
            float truePeak[2];
        };
        fragment half4 meter(Quad q [[stage_in]], constant Levels &levels [[buffer(0)]],
                             constant uint2 &mode [[buffer(1)]], constant float2 &size [[buffer(2)]]) {
            constexpr half3 green(0.19, 0.87, 0.41), yellow(1, 0.86, 0.32), black(0.035), cyan(0.22, 0.92, 0.98);
            if (mode.x == 2) {
                float cursor = (clamp(levels.correlation,-1.0f,1.0f)+1)*0.5f;
                return half4(q.uv.x >= min(cursor, 0.5f) && q.uv.x <= max(cursor, 0.5f)
                    ? (cursor < 0.5f ? yellow : cyan) : half3(0.23), 1);
            }
            float cell = q.uv.x*mode.y;
            uint i = min(mode.y-1, uint(cell));
            float lane = size.x/mode.y;
            if (min(fract(cell), 1-fract(cell))*lane < (mode.x == 0 ? 1 : 2)) return half4(black, 1);
            bool rms = mode.x == 1 && (i == 0 || i == 3);
            float range = mode.x == 0 ? 50 : 60;
            float value = mode.x == 0 ? levels.bands[i] : rms ? levels.rms[i == 0 ? 0 : 1] : levels.peak[i-1];
            float held = mode.x == 0 ? levels.bandHold[i] : rms ? -200 : levels.hold[i-1];
            float holdTop = clamp(-held/range, 0.0f, 1.0f)*(size.y-2);
            if (held >= -range && q.uv.y*size.y >= holdTop && q.uv.y*size.y < holdTop+2)
                return half4(yellow, 1);
            float segments = max(1.0f, floor(size.y/4));
            float cellY = q.uv.y*segments;
            bool lit = floor(cellY) >= segments-floor(clamp(1+value/range, 0.0f, 1.0f)*segments);
            return half4(lit && fract(cellY) < 1-segments/size.y ? (rms ? green*half(0.55) : green) : black, 1);
        }
        """
}

struct AnalysisMetalPlot: NSViewRepresentable {
    enum Kind: Equatable { case scope, spectrum, bands(Int), levels, phase }
    let presentation: AnalysisPresentation
    let kind: Kind
    var settings = AnalysisSettings()
    var ticker = 0

    func makeNSView(context: Context) -> AnalysisMetalView {
        AnalysisMetalView(presentation: presentation, kind: kind, settings: settings)
    }

    func updateNSView(_ view: AnalysisMetalView, context: Context) {
        view.configure(kind: kind, settings: settings, ticker: ticker)
    }

    static func dismantleNSView(_ view: AnalysisMetalView, coordinator: ()) { view.isPaused = true }
}

final class AnalysisMetalView: MTKView {
    private let presentation: AnalysisPresentation
    private var kind: AnalysisMetalPlot.Kind
    private var settings: AnalysisSettings
    private var ticker = 0
    private var previousSize = CGSize.zero
    private var lastChange = 0.0
    private var dirty = true
    private var scopeStart = -1
    private var glow: [MTLTexture] = []
    private var glowIndex = 0
    private var lastScopeTime = 0.0
    private var spectrum: MTLTexture?
    private var staging: MTLBuffer?
    private let stagingBusy = Atomic(false)
    private var uploaded = 0
    private var generation = -1
    private var lastLevels = IdmixLevels()
    private var lastRevision = -1

    init(presentation: AnalysisPresentation, kind: AnalysisMetalPlot.Kind, settings: AnalysisSettings) {
        self.presentation = presentation
        self.kind = kind
        self.settings = settings
        super.init(frame: .zero, device: presentation.graphics.device)
        enableSetNeedsDisplay = false
        colorPixelFormat = .bgra8Unorm
        clearColor = MTLClearColor(red: 0.035, green: 0.035, blue: 0.035, alpha: 1)
        preferredFramesPerSecond = 120
    }

    required init(coder: NSCoder) { fatalError("Programmatic view") }

    override func viewWillMove(toWindow newWindow: NSWindow?) {
        NotificationCenter.default.removeObserver(self, name: NSWindow.didChangeScreenNotification, object: window)
        super.viewWillMove(toWindow: newWindow)
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if let window {
            NotificationCenter.default.addObserver(self, selector: #selector(updateDisplayRate),
                                                   name: NSWindow.didChangeScreenNotification, object: window)
        }
        updateDisplayRate()
        isPaused = window == nil
        dirty = true
    }

    @objc private func updateDisplayRate() {
        preferredFramesPerSecond = window?.screen?.maximumFramesPerSecond ?? 120
    }

    func configure(kind: AnalysisMetalPlot.Kind, settings: AnalysisSettings, ticker: Int) {
        if self.kind != kind || self.settings != settings { dirty = true }
        self.kind = kind
        self.settings = settings
        if dirty || self.ticker != ticker { isPaused = window == nil }
        self.ticker = ticker
    }

    override func draw(_ dirtyRect: NSRect) {
        let now = CACurrentMediaTime()
        if drawableSize != previousSize { previousSize = drawableSize; dirty = true; glow.removeAll() }
        var levels: IdmixLevels?
        let changed: Bool
        switch kind {
        case .scope:
            changed = presentation.scope.written.load(ordering: .acquiring) > presentation.scope.submitted.load(ordering: .relaxed) ||
                presentation.scope.clearedAt.load(ordering: .acquiring) != scopeStart
        case .spectrum:
            changed = presentation.spectrumChanged(since: generation, end: uploaded)
        case .bands, .levels, .phase:
            let snapshot = presentation.summary.withLock { $0 }
            if snapshot.revision != lastRevision || dirty {
                var next = snapshot.levels
                changed = withUnsafeBytes(of: &next) { lhs in
                    withUnsafeBytes(of: &lastLevels) { rhs in memcmp(lhs.baseAddress!, rhs.baseAddress!, lhs.count) != 0 }
                }
                lastRevision = snapshot.revision
                levels = next
            } else { changed = false }
        }
        if changed || dirty { lastChange = now }
        let resting = now - lastChange > (kind == .scope ? settings.release * 2 : 0.35)
        guard changed || dirty || (kind == .scope && !resting) else {
            if resting { isPaused = true }
            return
        }
        guard let command = presentation.graphics.queue.makeCommandBuffer(), let pass = currentRenderPassDescriptor,
              let drawable = currentDrawable else { return }
        let encoded: Bool
        switch kind {
        case .scope: encoded = drawScope(command, pass: pass, now: now)
        case .spectrum: encoded = drawSpectrum(command, pass: pass)
        case .bands, .levels, .phase:
            encoded = drawMeter(command, pass: pass, levels: levels ?? lastLevels)
        }
        guard encoded else { return }
        if let levels { lastLevels = levels }
        dirty = false
        command.present(drawable)
        command.commit()
    }

    private func drawScope(_ command: MTLCommandBuffer, pass: MTLRenderPassDescriptor, now: Double) -> Bool {
        let gfx = presentation.graphics
        let ring = presentation.scope
        let reset = ring.clearedAt.load(ordering: .acquiring)
        if reset != scopeStart {
            scopeStart = reset
            glow.removeAll()
            glowIndex = 0
        }
        if glow.isEmpty {
            let desc = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .r16Float,
                width: max(1, Int(drawableSize.width)), height: max(1, Int(drawableSize.height)), mipmapped: false)
            desc.usage = [.renderTarget, .shaderRead]
            desc.storageMode = .private
            guard let a = gfx.device.makeTexture(descriptor: desc), let b = gfx.device.makeTexture(descriptor: desc) else { return false }
            glow = [a, b]
            glowIndex = 0
            lastScopeTime = 0
        }
        let output = glow[1 - glowIndex]
        let offscreen = MTLRenderPassDescriptor()
        let color = offscreen.colorAttachments[0]!
        color.texture = output
        color.loadAction = lastScopeTime == 0 ? .clear : .dontCare
        color.clearColor = MTLClearColor(red: 0, green: 0, blue: 0, alpha: 1)
        color.storeAction = .store
        guard let encoder = command.makeRenderCommandEncoder(descriptor: offscreen) else { return false }
        if lastScopeTime != 0 {
            var decay = Float(exp(-4 * (now - lastScopeTime) / settings.release))
            encoder.setRenderPipelineState(gfx.fade)
            encoder.setFragmentTexture(glow[glowIndex], index: 0)
            encoder.setFragmentBytes(&decay, length: MemoryLayout<Float>.stride, index: 0)
            encoder.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 3)
        }
        let end = ring.written.load(ordering: .acquiring)
        let submitted = ring.submitted.load(ordering: .relaxed)
        let begin = max(reset, submitted - 1, ring.consumed.load(ordering: .acquiring))
        let draw = end > submitted && end - begin > 1
        if draw {
            let radius = max(1, min(bounds.width, bounds.height) / 2 - 2)
            var scale = SIMD2(Float(2 * radius / max(1, bounds.width)), Float(2 * radius / max(1, bounds.height)))
            var start = UInt32(begin & (AnalysisVertexRing.capacity - 1))
            encoder.setRenderPipelineState(gfx.trace)
            encoder.setVertexBuffer(ring.buffer, offset: 0, index: 0)
            encoder.setVertexBytes(&start, length: MemoryLayout<UInt32>.stride, index: 1)
            encoder.setVertexBytes(&scale, length: MemoryLayout<SIMD2<Float>>.stride, index: 2)
            encoder.drawPrimitives(type: .lineStrip, vertexStart: 0, vertexCount: end - begin)
        }
        encoder.endEncoding()
        guard let screen = command.makeRenderCommandEncoder(descriptor: pass) else { return false }
        screen.setRenderPipelineState(gfx.glow)
        screen.setFragmentTexture(output, index: 0)
        screen.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 3)
        screen.endEncoding()
        if draw || reset > ring.consumed.load(ordering: .acquiring) {
            let through = draw ? end - 1 : reset
            command.addCompletedHandler { _ in ring.complete(through: through) }
            if draw { ring.submitted.store(end, ordering: .relaxed) }
        }
        lastScopeTime = now
        glowIndex = 1 - glowIndex
        return true
    }

    private func drawSpectrum(_ command: MTLCommandBuffer, pass: MTLRenderPassDescriptor) -> Bool {
        let gfx = presentation.graphics
        let width = AnalysisPresentation.width, rows = AnalysisPresentation.rows
        let stride = rows * MemoryLayout<Float>.stride
        if spectrum == nil {
            let desc = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .r32Float, width: rows, height: width, mipmapped: false)
            desc.usage = .shaderRead
            desc.storageMode = .private
            spectrum = gfx.device.makeTexture(descriptor: desc)
            staging = gfx.device.makeBuffer(length: stride * width, options: .storageModeShared)
        }
        guard let spectrum, let staging else { return false }
        if presentation.spectrumChanged(since: generation, end: uploaded) &&
            !stagingBusy.exchange(true, ordering: .acquiring) {
            let next = presentation.copySpectrum(to: staging, generation: generation, end: uploaded)
            if next.start < next.end, let blit = command.makeBlitCommandEncoder() {
                var cursor = next.start
                while cursor < next.end {
                    let row = cursor & (width - 1)
                    let count = min(next.end - cursor, width - row)
                    blit.copy(from: staging, sourceOffset: row * stride, sourceBytesPerRow: stride,
                              sourceBytesPerImage: stride * count, sourceSize: MTLSize(width: rows, height: count, depth: 1),
                              to: spectrum, destinationSlice: 0, destinationLevel: 0,
                              destinationOrigin: MTLOrigin(x: 0, y: row, z: 0))
                    cursor += count
                }
                blit.endEncoding()
            }
            command.addCompletedHandler { [self] _ in stagingBusy.store(false, ordering: .releasing) }
            generation = next.generation
            uploaded = next.end
        }
        guard let encoder = command.makeRenderCommandEncoder(descriptor: pass) else { return false }
        var state = SIMD4(UInt32(uploaded & (width - 1)), UInt32(min(width, uploaded)), settings.palette.index, 0)
        var style = SIMD4(Float(settings.reference), Float(settings.range), Float(settings.curve), 0)
        encoder.setRenderPipelineState(gfx.spectrum)
        encoder.setFragmentTexture(spectrum, index: 0)
        encoder.setFragmentBytes(&state, length: MemoryLayout<SIMD4<UInt32>>.stride, index: 0)
        encoder.setFragmentBytes(&style, length: MemoryLayout<SIMD4<Float>>.stride, index: 1)
        encoder.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 3)
        encoder.endEncoding()
        return true
    }

    private func drawMeter(_ command: MTLCommandBuffer, pass: MTLRenderPassDescriptor, levels: IdmixLevels) -> Bool {
        guard let encoder = command.makeRenderCommandEncoder(descriptor: pass) else { return false }
        var mode: SIMD2<UInt32>
        switch kind {
        case .bands(let count): mode = SIMD2(0, UInt32(max(1, count)))
        case .levels: mode = SIMD2(1, 4)
        default: mode = SIMD2(2, 1)
        }
        var values = levels
        var size = SIMD2(Float(bounds.width), Float(bounds.height))
        encoder.setRenderPipelineState(presentation.graphics.meter)
        encoder.setFragmentBytes(&values, length: MemoryLayout<IdmixLevels>.stride, index: 0)
        encoder.setFragmentBytes(&mode, length: MemoryLayout<SIMD2<UInt32>>.stride, index: 1)
        encoder.setFragmentBytes(&size, length: MemoryLayout<SIMD2<Float>>.stride, index: 2)
        encoder.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 3)
        encoder.endEncoding()
        return true
    }
}
