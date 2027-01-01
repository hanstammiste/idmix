import AppKit
import SwiftUI

/// A level fader over positions 0...100. Dragging is relative, so a click never jumps the level.
/// The cap follows the pointer itself; the device is sent at most 30 values a second.
struct Fader: View {
    @Binding var value: Double
    var vertical = false
    var tint = Color.accentColor
    /// Position the cap sticks to while dragged past it.
    var snap: Double? = nil
    /// Fill from the middle (pan) instead of from the start.
    var centred = false
    /// New position after `steps` fine scroll steps with Option held.
    var nudge: ((Double, Int) -> Double)? = nil
    @Environment(\.isEnabled) private var enabled
    @LocalState private var live: Double?
    @LocalState private var start: Double?
    @LocalState private var sent = Date.distantPast
    @LocalState private var settle: Task<Void, Never>?
    @LocalState private var wheel = ScrollSteps()
    @GestureState private var dragging = false

    static let cap: CGFloat = 30
    private var long: CGFloat { centred ? 12 : vertical ? Self.cap : 26 }
    private var across: CGFloat { centred ? 12 : vertical ? 20 : 17 }

    var body: some View {
        GeometryReader { proxy in
            let travel = max(1, (vertical ? proxy.size.height : proxy.size.width) - long)
            let shown = live ?? value
            let offset = travel * shown / 100
            let from = centred ? travel / 2 : -long / 2
            ZStack(alignment: vertical ? .bottom : .leading) {
                bar(length: nil, color: tint.opacity(0.24))
                bar(length: abs(offset - from), color: tint)
                    .offset(x: vertical ? 0 : min(offset, from) + long / 2,
                            y: vertical ? -(min(offset, from) + long / 2) : 0)
                cap.offset(x: vertical ? 0 : offset, y: vertical ? -offset : 0)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: vertical ? .bottom : .leading)
            .contentShape(.rect)
            .gesture(DragGesture(minimumDistance: 1)
                .updating($dragging) { _, active, _ in active = true }
                .onChanged { drag in
                    settle?.cancel()
                    let origin = start ?? shown
                    start = origin
                    let delta = vertical ? -drag.translation.height : drag.translation.width
                    var next = min(100, max(0, origin + delta / travel * 100))
                    if let snap, abs(next - snap) * travel / 100 < 6 { next = snap }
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
            .simultaneousGesture(TapGesture(count: 2).onEnded {
                guard centred, let snap else { return }
                settle?.cancel()
                live = nil
                value = snap
            })
        }
        .frame(width: vertical ? across + 2 : nil, height: vertical ? nil : across + 2)
        .opacity(enabled ? 1 : 0.4)
        .onHover { inside in
            if inside, enabled, nudge != nil {
                wheel.watch { steps in
                    step(Double(steps))
                }
            } else {
                wheel.stop()
            }
        }
        .onDisappear { wheel.stop() }
        .focusable(enabled, interactions: .activate)
        .onMoveCommand { direction in
            switch direction {
            case .up, .right: step(1)
            case .down, .left: step(-1)
            @unknown default: break
            }
        }
        .accessibilityElement()
        .accessibilityAdjustableAction { step($0 == .increment ? 2 : -2) }
    }

    /// Holds the cap until the device has echoed the last value back.
    private func release() {
        settle = Task { @MainActor in
            do { try await Task.sleep(for: .milliseconds(250)) } catch { return }
            live = nil
        }
    }

    @ViewBuilder private var cap: some View {
        if centred {
            Circle().fill(.white).shadow(color: .black.opacity(0.35), radius: 2, y: 1)
                .frame(width: long, height: across)
        } else {
            let shape = RoundedRectangle(cornerRadius: 4)
            let width: CGFloat = vertical ? across : long
            let height: CGFloat = vertical ? long : across
            shape.fill(LinearGradient(colors: [Color(white: 0.93), Color(white: 0.6), Color(white: 0.84)],
                                      startPoint: vertical ? .top : .leading, endPoint: vertical ? .bottom : .trailing))
                .overlay { Rectangle().fill(.black.opacity(0.65)).frame(width: vertical ? width : 2, height: vertical ? 2 : height) }
                .overlay { shape.strokeBorder(.black.opacity(0.35), lineWidth: 0.5) }
                .shadow(color: .black.opacity(0.45), radius: 2, y: 2)
                .frame(width: width, height: height)
        }
    }

    private func bar(length: CGFloat?, color: Color) -> some View {
        let width: CGFloat? = vertical ? 5 : length
        let height: CGFloat? = vertical ? length : 5
        return Capsule().fill(color).frame(width: width, height: height)
    }

    private func step(_ amount: Double) {
        guard enabled else { return }
        if let nudge {
            settle?.cancel()
            let next = nudge(live ?? value, Int(amount))
            live = next
            value = next
            release()
        } else {
            value = min(100, max(0, value + amount))
        }
    }
}

/// Turns Option + scroll into whole steps while the pointer is over one fader or knob.
@MainActor final class ScrollSteps {
    private var monitor: Any?
    private var step: ((Int) -> Void)?
    private var pending = 0.0

    func watch(_ step: @escaping (Int) -> Void) {
        stop()
        self.step = step
        monitor = NSEvent.addLocalMonitorForEvents(matching: .scrollWheel) { [weak self] event in
            guard event.modifierFlags.contains(.option) else { return event }
            guard event.momentumPhase.isEmpty else { return nil }
            // Up (wheel or fingers) is louder, whatever the scroll direction setting.
            let delta = event.scrollingDeltaY * (event.isDirectionInvertedFromDevice ? -1 : 1)
            // A trackpad reports points, a wheel reports notches.
            let amount: Double = event.hasPreciseScrollingDeltas ? delta / 12 : delta == 0 ? 0 : delta > 0 ? 1 : -1
            MainActor.assumeIsolated { self?.add(amount) }
            return nil
        }
    }

    private func add(_ amount: Double) {
        pending += amount
        let steps = Int(pending)
        pending -= Double(steps)
        if steps != 0 { step?(steps) }
    }

    func stop() {
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
        step = nil
        pending = 0
    }
}

/// A key that fills with its colour while engaged.
struct KeyStyle: ButtonStyle {
    let on: Bool
    var tint = Color.accentColor
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .foregroundStyle(on ? Color.white : Color.primary)
            .padding(.horizontal, 7)
            .padding(.vertical, 4)
            .background(on ? AnyShapeStyle(tint) : AnyShapeStyle(.primary.opacity(0.09)), in: .rect(cornerRadius: 7))
            .opacity(!enabled ? 0.4 : configuration.isPressed ? 0.7 : 1)
            .contentShape(.rect)
    }
}
