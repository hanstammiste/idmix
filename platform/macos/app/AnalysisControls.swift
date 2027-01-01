import AppKit
import SwiftUI
import UniformTypeIdentifiers

struct AnalysisControlPanel: View {
    let tab: AnalysisTab
    @Binding var settings: AnalysisSettings
    @Environment(\.dismiss) private var dismiss
    /// What Cancel returns to: the settings as they were when the panel opened.
    @LocalState private var opened: AnalysisSettings?

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("\(tab.rawValue) Settings").font(.headline).accessibilityAddTraits(.isHeader)
            if tab == .vector {
                VStack(alignment: .leading, spacing: 8) {
                    timed("Release Time", $settings.release, in: 0.1...3, digits: 1)
                    on("Decode M/S", $settings.decodeMS)
                    on("X/Y-Mode", $settings.xyMode)
                    on("Enable Auto Gain", $settings.autoGain)
                    timed("Rise Time AGC", $settings.agcRise, in: 0.1...10, digits: 1).disabled(!settings.autoGain)
                    on("Show Phase Meter", $settings.phaseMeter)
                    timed("Phase Meter Int. Time", $settings.phaseIntegration, in: 0.1...2, digits: 2).disabled(!settings.phaseMeter)
                }
            } else if tab == .spectrum {
                Form {
                    Picker("Channel", selection: $settings.channel) {
                        ForEach(AnalysisSettings.Channel.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                    }
                    Toggle("Frequency reassignment", isOn: $settings.reassign)
                    Picker("FFT size", selection: $settings.fftSize) {
                        ForEach([512, 1024, 2048, 4096, 8192, 16384], id: \.self) { Text("\($0) samples").tag($0) }
                    }
                    decibels("Reference level", $settings.reference, in: -60...12)
                    decibels("Display range", $settings.range, in: 20...120)
                    Picker("Compress / expand", selection: $settings.curve) {
                        Text("Compress").tag(0.55)
                        Text("Linear").tag(1.0)
                        Text("Expand").tag(1.75)
                    }
                    Picker("Colour scheme", selection: $settings.palette) {
                        ForEach(AnalysisSettings.Palette.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                    }
                    Picker("Scroll speed", selection: $settings.speed) {
                        Text("Slow (30 columns/s)").tag(30)
                        Text("Medium (60 columns/s)").tag(60)
                        Text("Fast (120 columns/s)").tag(120)
                        Text("Very fast (240 columns/s)").tag(240)
                    }
                    frequency("Lowest frequency", $settings.low, choices: [20, 50, 100, 200, 500, 1000, 2000])
                    frequency("Highest frequency", $settings.high, choices: [4000, 8000, 12000, 16000, 20000, 40000, 80000])
                    Toggle("Show frequency grid", isOn: $settings.grid)
                    Toggle("Note cursor (A4 = 440 Hz)", isOn: $settings.noteCursor)
                }
            } else {
                Text("Peak shows sample peaks. RMS uses AES17 calibration: a full-scale sine reads 0 dBFS.")
                    .foregroundStyle(.secondary)
            }
            Divider()
            HStack(spacing: 6) {
                Button("Load…", action: load)
                Button("Save…", action: save)
                Button("Default") { settings = AnalysisSettings() }
                    .help("Restore all analysis settings to their defaults")
                Spacer()
                Button("Cancel") {
                    if let opened { settings = opened }
                    dismiss()
                }
                .keyboardShortcut(.cancelAction)
                Button("Done") { dismiss() }.keyboardShortcut(.defaultAction)
            }
        }
        .onAppear { if opened == nil { opened = settings } }
        .padding(14)
        .frame(width: 420)
    }

    private func timed(_ label: String, _ value: Binding<Double>, in range: ClosedRange<Double>, digits: Int) -> some View {
        HStack(spacing: 8) {
            Text(label).frame(width: 140, alignment: .leading)
            TextField(label, value: Binding { value.wrappedValue } set: { value.wrappedValue = min(range.upperBound, max(range.lowerBound, $0)) },
                      format: .number.precision(.fractionLength(digits)))
                .labelsHidden().multilineTextAlignment(.trailing).monospacedDigit()
                .frame(width: 56)
            Text("s").foregroundStyle(.secondary)
            Slider(value: value, in: range)
                .labelsHidden()
                .accessibilityLabel(label)
        }
    }

    private func on(_ label: String, _ value: Binding<Bool>) -> some View {
        HStack(spacing: 8) {
            Text(label).frame(width: 140, alignment: .leading)
            Toggle("On", isOn: value).accessibilityLabel(label)
        }
    }

    private func save() {
        let panel = NSSavePanel()
        panel.allowedContentTypes = [.json]
        panel.nameFieldStringValue = "idmix analysis settings.json"
        let current = settings
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do { try JSONEncoder().encode(current).write(to: url) } catch { NSAlert(error: error).runModal() }
    }

    private func load() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.json]
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do { settings = try JSONDecoder().decode(AnalysisSettings.self, from: Data(contentsOf: url)) }
        catch { NSAlert(error: error).runModal() }
    }

    private func decibels(_ label: String, _ value: Binding<Double>, in range: ClosedRange<Double>) -> some View {
        Stepper(value: value, in: range, step: 1) {
            Text("\(label): \(value.wrappedValue.formatted(.number.precision(.fractionLength(0)))) dB")
        }
    }

    private func frequency(_ label: String, _ value: Binding<Int>, choices: [Int]) -> some View {
        Picker(label, selection: value) {
            ForEach(choices, id: \.self) { Text("\($0) Hz").tag($0) }
        }
    }
}
