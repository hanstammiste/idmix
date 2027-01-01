import SwiftUI

@MainActor final class SmartGainState: ObservableObject {
    enum Phase: Equatable { case setup, starting, running, stopping, results }

    @Published var presented = false
    @Published private(set) var phase: Phase = .setup
    @Published private(set) var selected = [false, false]
    @Published private(set) var canUndo = false
    @Published private(set) var message: String?
    private(set) var assigned = [false, false]
    private(set) var before = [0.0, 0.0]
    private(set) var after = [0.0, 0.0]
    private(set) var results = [0, 0]
    private(set) var succeeded = false
    private(set) var startedAt = Date()
    private(set) var countdown = 0.0
    private(set) var duration = 0.0
    private var task: Task<Void, Never>?

    var failed: [Bool] { zip(assigned, results).map { $0 && $1 != 1 } }
    var busy: Bool { phase == .starting || phase == .running || phase == .stopping }

    func beginSetup() {
        if !busy { phase = .setup; message = nil }
        presented = true
    }

    func reset() {
        task?.cancel()
        presented = false
        phase = .setup
        selected = [false, false]
        assigned = [false, false]
        canUndo = false
        message = nil
    }

    func select(_ input: Int, _ on: Bool, model: IDMixModel) {
        guard model.editable, phase == .setup, on != selected[input] else { return }
        selected[input] = on
        model.set("SgArmed(\(input))", on)
    }

    func start(_ selection: [Bool], model: IDMixModel) {
        guard model.editable, !busy, selection.contains(true) else { return }
        assigned = selection
        message = nil
        phase = .starting
        presented = true
        for (input, armed) in selection.enumerated() { model.set("SgArmed(\(input))", armed) }
        task = Task { @MainActor [weak self, weak model] in
            // The iD2 can drop a trigger sent immediately after arming.
            do { try await Task.sleep(for: .milliseconds(400)) } catch { return }
            guard let self, let model, model.editable, phase == .starting, model.integer("SgStatus") != 1 else { return }
            model.set("SgTrigger", 1)
            do { try await Task.sleep(for: .seconds(3)) } catch { return }
            guard phase == .starting else { return }
            phase = .setup
            message = "SmartGain did not start. Check the input selection and try again."
        }
    }

    func stop(model: IDMixModel) {
        guard model.editable, busy else { return }
        task?.cancel()
        phase = .stopping
        model.set("SgTrigger", 0)
        task = Task { @MainActor [weak self, weak model] in
            do { try await Task.sleep(for: .seconds(2)) } catch { return }
            guard let self, let model, phase == .stopping else { return }
            if model.integer("SgStatus") == 1 {
                phase = .running
                message = "SmartGain is still measuring. Try stopping again."
            } else {
                close()
            }
        }
    }

    func undo(model: IDMixModel) {
        guard canUndo, !busy, model.editable else { return }
        model.set("SgTrigger", 2)
        canUndo = false
        close()
    }

    func close() {
        phase = .setup
        presented = false
    }

    func receive(_ control: String, model: IDMixModel) {
        switch control {
        case "SgArmed(0)", "SgArmed(1)":
            if phase == .setup {
                let input = control == "SgArmed(0)" ? 0 : 1
                let armed = model.flag(control)
                if armed != selected[input] { selected[input] = armed }
            }
        case "SgStatus":
            let status = model.integer(control)
            if status == 1 && (phase != .running && phase != .stopping) {
                task?.cancel()
                if phase != .starting {
                    let armed = (0..<2).map { model.flag("SgArmed(\($0))") }
                    assigned = armed.contains(true) ? armed : selected
                }
                before = gains(model)
                startedAt = .now
                countdown = Double(model.integer("SgCountdown")) / 1000
                duration = Double(model.integer("SgDuration")) / 1000
                phase = .running
                presented = true
            } else if status != 1 && phase == .stopping {
                task?.cancel()
                close()
            } else if status != 1 && phase == .running {
                after = gains(model)
                results = (0..<2).map { model.integer("SgResult(\($0))") }
                if !assigned.contains(true) { assigned = results.map { $0 != 0 } }
                if assigned.contains(true) { selected = assigned }
                succeeded = status == 2
                canUndo = true
                phase = .results
            }
        default: break
        }
    }

    private func gains(_ model: IDMixModel) -> [Double] { (0..<2).map { model.number("Gain(\($0))") } }
}

struct SmartGainButton: View {
    @ObservedObject var model: IDMixModel
    @ObservedObject var state: SmartGainState

    var body: some View {
        Button("SmartGain", systemImage: "waveform.badge.magnifyingglass", action: state.beginSetup)
            .labelStyle(.titleOnly)
            .disabled(!model.ready && !state.busy)
            .sheet(isPresented: $state.presented) {
                SmartGainPanel(model: model, state: state)
                    .interactiveDismissDisabled(state.busy)
            }
    }
}

private struct SmartGainPanel: View {
    @ObservedObject var model: IDMixModel
    @ObservedObject var state: SmartGainState

    private let targets = [(-18, "Safe (−18 dBFS)"), (-12, "Standard (−12 dBFS)"), (-9, "Impact (−9 dBFS)"), (-6, "Hot (−6 dBFS)")]
    private let times = [3, 5, 10, 20, 30].map { ($0 * 1000, "\($0) s") }
    private let outcomes = ["No result", "Pass", "Timed out", "Too hot", "No signal"]

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("SmartGain").font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader)
            switch state.phase {
            case .setup: setup
            case .starting, .running, .stopping: progress
            case .results: report
            }
            if let message = state.message {
                Label(message, systemImage: "exclamationmark.triangle")
                    .font(.callout).foregroundStyle(.secondary)
            }
        }
        .padding(24)
        .frame(width: 520)
    }

    private var setup: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Choose the inputs to measure, then perform at your loudest after the countdown.")
                .foregroundStyle(.secondary)
            LabeledContent("Status", value: model.display("SgStatus") ?? "Unavailable")
                .font(.callout)
            HStack {
                Text("Inputs to measure").font(.headline)
                Spacer()
                Button("Select All") { for i in 0..<2 { state.select(i, true, model: model) } }
                    .disabled(!model.editable || !state.selected.contains(false))
                Button("Clear All") { for i in 0..<2 { state.select(i, false, model: model) } }
                    .disabled(!model.editable || !state.selected.contains(true))
            }
            ForEach(0..<2, id: \.self) { input in
                HStack {
                    VStack(alignment: .leading, spacing: 3) {
                        Toggle(name(input), isOn: Binding { state.selected[input] } set: { state.select(input, $0, model: model) })
                            .disabled(!model.editable)
                        let result = model.integer("SgResult(\(input))")
                        if outcomes.indices.contains(result), result != 0 {
                            Text("Last result: \(outcomes[result])").font(.caption).foregroundStyle(.secondary)
                        }
                    }
                    Spacer()
                    ControlChoice(model: model, title: "Target", control: "SgTarget(\(input))", choices: targets)
                        .accessibilityLabel("Target for \(name(input))")
                        .fixedSize()
                }
            }
            Divider()
            ControlChoice(model: model, title: "Measurement time", control: "SgDuration", choices: times)
            ControlChoice(model: model, title: "Countdown", control: "SgCountdown", choices: [(0, "Off")] + times)
            if !model.editable { Text("Device writes are disabled.").font(.caption).foregroundStyle(.secondary) }
            HStack {
                Button("Close", action: state.close).keyboardShortcut(.cancelAction)
                if state.canUndo { Button("Undo Last Run") { state.undo(model: model) }.disabled(!model.editable) }
                Spacer()
                Button("Start") { state.start(state.selected, model: model) }
                    .keyboardShortcut(.defaultAction)
                    .disabled(!model.editable || !state.selected.contains(true))
            }
        }
    }

    private var progress: some View {
        VStack(spacing: 15) {
            if state.phase == .running {
                TimelineView(.periodic(from: state.startedAt, by: 0.1)) { context in
                    let elapsed = max(0, context.date.timeIntervalSince(state.startedAt))
                    let countingDown = elapsed < state.countdown
                    let remaining = max(0, (countingDown ? state.countdown : state.countdown + state.duration) - elapsed)
                    VStack(spacing: 8) {
                        Text(countingDown ? "Get ready" : remaining > 0 ? "Measuring" : "Reading results…")
                            .font(.headline)
                        Text("\(Int(remaining.rounded(.up))) s").font(.system(size: 44, weight: .medium).monospacedDigit())
                        if !countingDown && remaining > 0 { Text("Perform at your loudest.").foregroundStyle(.secondary) }
                        if remaining > 0 {
                            ProgressView(value: remaining, total: max(1, countingDown ? state.countdown : state.duration))
                                .accessibilityLabel(countingDown ? "Countdown" : "Measurement time remaining")
                        } else { ProgressView().controlSize(.small) }
                    }
                }
            } else {
                ProgressView(state.phase == .starting ? "Arming inputs…" : "Stopping…").controlSize(.small)
            }
            HStack {
                Spacer()
                Button("Stop") { state.stop(model: model) }
                    .keyboardShortcut(.cancelAction)
                    .disabled(!model.editable || state.phase == .stopping)
            }
        }
        .frame(minHeight: 140)
    }

    private var report: some View {
        let assigned = state.assigned.filter { $0 }.count
        let failed = state.failed.filter { $0 }.count
        return VStack(alignment: .leading, spacing: 14) {
            Text(state.succeeded ? "Measurement complete" : "SmartGain didn’t finish").font(.headline)
            Text("Assigned: \(assigned) · Successful: \(assigned - failed) · Unsuccessful: \(failed) · Unassigned: \(2 - assigned)")
                .foregroundStyle(.secondary)
            ForEach(0..<2, id: \.self) { input in
                if state.assigned[input] {
                    let result = state.results[input]
                    LabeledContent(name(input)) {
                        Text("\(outcomes.indices.contains(result) ? outcomes[result] : "Unknown result") · \(decibels(state.after[input])) (was \(decibels(state.before[input])))")
                            .monospacedDigit()
                    }
                }
            }
            if state.results.enumerated().contains(where: { state.assigned[$0.offset] && ($0.element == 2 || $0.element == 4) }) {
                Text("Perform louder during the measurement, or choose a longer measurement time.")
                    .font(.callout).foregroundStyle(.secondary)
            }
            Divider()
            HStack {
                Button("Undo") { state.undo(model: model) }.disabled(!model.editable)
                Button("Retry Failed") { state.start(state.failed, model: model) }.disabled(!model.editable || failed == 0)
                Button("Retry All") { state.start(state.assigned, model: model) }.disabled(!model.editable || assigned == 0)
                Spacer()
                Button("Keep", action: state.close).keyboardShortcut(.defaultAction)
            }
        }
    }

    private func name(_ input: Int) -> String {
        model.strips.first { $0.input == input }?.name ?? "Mic \(input + 1)"
    }
}
