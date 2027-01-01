import AppKit
import SwiftUI

/// A dial for one processing value. Drag up or down (⇧ for fine); a click changes nothing.
struct InputKnob: View {
    let title: String
    let value: Binding<Double>
    let range: ClosedRange<Double>
    let step: Double
    let format: String
    let logarithmic: Bool
    let editablePrecision: Int?
    var size: CGFloat = 42
    @Environment(\.isEnabled) private var enabled
    /// Dial position and pointer height at the last drag event, while dragging.
    @LocalState private var drag: (position: Double, y: Double)?
    @GestureState private var dragging = false

    init(_ title: String, value: Binding<Double>, range: ClosedRange<Double>, step: Double,
         format: String, logarithmic: Bool = false, editablePrecision: Int? = nil, size: CGFloat = 42) {
        self.size = size
        self.title = title; self.value = value; self.range = range; self.step = step
        self.format = format; self.logarithmic = logarithmic; self.editablePrecision = editablePrecision
    }

    private var position: Double {
        let clamped = value.wrappedValue.clipped(to: range)
        return logarithmic ? log(clamped / range.lowerBound) / log(range.upperBound / range.lowerBound)
            : (clamped - range.lowerBound) / (range.upperBound - range.lowerBound)
    }

    private func move(to position: Double) {
        let t = position.clipped(to: 0...1)
        let raw = logarithmic ? range.lowerBound * pow(range.upperBound / range.lowerBound, t)
            : range.lowerBound + t * (range.upperBound - range.lowerBound)
        change(raw)
    }

    private func change(_ raw: Double) {
        guard raw.isFinite else { return }
        let next = raw.rounded(to: step).clipped(to: range)
        if next != value.wrappedValue { value.wrappedValue = next }
    }

    var body: some View {
        let shown = String(format: format, value.wrappedValue)
        VStack(spacing: 4) {
            Text(title).font(.caption.weight(.medium)).accessibilityHidden(true)
            dial
                .frame(width: 42, height: 42)
                .scaleEffect(size / 42)
                .frame(width: size, height: size)
                .contentShape(.circle)
                .gesture(DragGesture(minimumDistance: 1, coordinateSpace: .global)
                    .updating($dragging) { _, active, _ in active = true }
                    .onChanged { gesture in
                        // Accumulated unrounded, so slow drags still cross a step.
                        let last = drag ?? (position, gesture.startLocation.y)
                        let speed = NSEvent.modifierFlags.contains(.shift) ? 0.2 : 1
                        let next = (last.position + (last.y - gesture.location.y) * speed / 150).clipped(to: 0...1)
                        drag = (next, gesture.location.y)
                        move(to: next)
                    }
                    .onEnded { _ in drag = nil })
                .onChange(of: dragging) { _, active in if !active { drag = nil } }
                .focusable(enabled, interactions: .activate)
                .onMoveCommand { direction in
                    switch direction {
                    case .up, .right: change(value.wrappedValue + step)
                    case .down, .left: change(value.wrappedValue - step)
                    @unknown default: break
                    }
                }
                .accessibilityElement()
                .accessibilityLabel(title)
                .accessibilityValue(shown)
                .accessibilityAdjustableAction {
                    let amount = logarithmic ? 0.02 : max(0.02, step / (range.upperBound - range.lowerBound))
                    move(to: position + ($0 == .increment ? amount : -amount))
                }
            if let editablePrecision {
                TextField("\(title) value", value: Binding(get: { value.wrappedValue }, set: change),
                          format: .number.grouping(.never).precision(.fractionLength(editablePrecision)))
                    .labelsHidden().multilineTextAlignment(.center).font(.caption.monospacedDigit())
                    .frame(width: 62)
            } else {
                Text(shown).font(.caption.monospacedDigit()).foregroundStyle(.secondary).accessibilityHidden(true)
            }
        }
        .frame(maxWidth: .infinity)
        .opacity(enabled ? 1 : 0.4)
    }

    private var dial: some View {
        let turn = position
        return ZStack {
            arc(1).stroke(.primary.opacity(0.14), style: StrokeStyle(lineWidth: 3.5, lineCap: .round))
            arc(turn).stroke(Color.accentColor, style: StrokeStyle(lineWidth: 3.5, lineCap: .round))
            Circle().fill(LinearGradient(colors: [Color(white: 0.42), Color(white: 0.18)], startPoint: .top, endPoint: .bottom))
                .padding(7)
                .shadow(color: .black.opacity(0.4), radius: 2, y: 1)
            Capsule().fill(.white).frame(width: 2.5, height: 9)
                .offset(y: -8)
                .rotationEffect(.degrees(-135 + 270 * turn))
        }
    }

    /// The 270° scale, open at the bottom.
    private func arc(_ fraction: Double) -> some Shape {
        Circle().trim(from: 0, to: 0.75 * fraction).rotation(.degrees(135))
    }
}

/// The monitor level, drawn like the iD's own knob: slits light up to the level.
/// `value` is a position 0...100. Drag up or down (a click changes nothing); ⌥-scroll for steps.
struct MonitorKnob: View {
    @Binding var value: Double
    let nudge: (Double, Int) -> Double
    @Environment(\.isEnabled) private var enabled
    @Environment(\.colorScheme) private var scheme
    @LocalState private var live: Double?
    @LocalState private var start: Double?
    @LocalState private var sent = Date.distantPast
    @LocalState private var settle: Task<Void, Never>?
    @LocalState private var wheel = ScrollSteps()
    @GestureState private var dragging = false

    private var turn: Double { (live ?? value) / 100 }

    var body: some View {
        face
            .contentShape(.circle)
            .opacity(enabled ? 1 : 0.4)
            .gesture(DragGesture(minimumDistance: 1, coordinateSpace: .global)
                .updating($dragging) { _, active, _ in active = true }
                .onChanged { drag in
                    settle?.cancel()
                    let origin = start ?? live ?? value
                    start = origin
                    let next = (origin - drag.translation.height / 2).clipped(to: 0...100)
                    live = next
                    if drag.time.timeIntervalSince(sent) >= 1.0 / 30 {
                        sent = drag.time
                        value = next
                    }
                }
                .onEnded { _ in
                    if let live { value = live }
                    start = nil
                    release()
                })
            .onChange(of: dragging) { _, active in
                if !active && start != nil {
                    start = nil
                    release()
                }
            }
            .onHover { inside in
                if inside, enabled {
                    wheel.watch { steps in move(steps) }
                } else {
                    wheel.stop()
                }
            }
            .onDisappear { wheel.stop() }
            .focusable(enabled, interactions: .activate)
            .onMoveCommand { direction in
                switch direction {
                case .up, .right: move(1)
                case .down, .left: move(-1)
                @unknown default: break
                }
            }
            .accessibilityElement()
            .accessibilityAdjustableAction { move($0 == .increment ? 1 : -1) }
    }

    private func move(_ steps: Int) {
        guard enabled else { return }
        settle?.cancel()
        let next = nudge(live ?? value, steps)
        live = next
        value = next
        release()
    }

    /// Holds the position until the device has echoed the last value back.
    private func release() {
        settle = Task { @MainActor in
            do { try await Task.sleep(for: .milliseconds(250)) } catch { return }
            live = nil
        }
    }

    /// A ring of level slits open at the bottom around a knurled knob: black, or off-white in light mode.
    private var face: some View {
        let slits = 27
        let light = scheme == .light
        let ink: Color = light ? .black : .white
        func gray(_ dark: Double, _ bright: Double) -> Color { Color(white: light ? bright : dark) }
        return ZStack {
            Circle().fill(gray(0.06, 0.93))
            Circle().strokeBorder(ink.opacity(0.14), lineWidth: 1)
            ForEach(0..<slits, id: \.self) { i in
                let lit = turn > 0 && Double(i) / Double(slits - 1) <= turn + 0.0001
                Capsule().fill(ink.opacity(lit ? (light ? 0.8 : 0.95) : 0.16))
                    .frame(width: 3.5, height: 12)
                    .offset(y: -68)
                    .rotationEffect(.degrees(-135 + 270 * Double(i) / Double(slits - 1)))
            }
            ZStack {
                Circle().fill(gray(0.03, 0.9))
                // Knurled edge.
                Circle().strokeBorder(gray(0.26, 0.72), style: StrokeStyle(lineWidth: 5, dash: [2, 2.4]))
                Circle().fill(LinearGradient(colors: [gray(0.24, 0.99), gray(0.11, 0.88)], startPoint: .top, endPoint: .bottom))
                    .padding(6)
                Circle().strokeBorder(ink.opacity(0.18), lineWidth: 0.5).padding(6)
            }
            .frame(width: 100, height: 100)
            .shadow(color: .black.opacity(light ? 0.25 : 0.7), radius: 5, y: 3)
        }
        .frame(width: 168, height: 168)
    }
}
