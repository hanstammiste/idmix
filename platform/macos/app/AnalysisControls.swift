import SwiftUI

struct AnalysisControlPanel: View {
    let tab: AnalysisTab
    @Binding var settings: AnalysisSettings

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("\(tab.rawValue) Settings").font(.headline).accessibilityAddTraits(.isHeader)
            if tab == .vector {
                Form {
                    seconds("Release time", $settings.release, in: 0.1...1.4)
                    Toggle("Decode M/S", isOn: $settings.decodeMS)
                    Toggle("X/Y mode", isOn: $settings.xyMode)
                    Toggle("Auto gain", isOn: $settings.autoGain)
                    seconds("AGC rise time", $settings.agcRise, in: 0.1...10).disabled(!settings.autoGain)
                    Toggle("Show phase meter", isOn: $settings.phaseMeter)
                    seconds("Phase integration time", $settings.phaseIntegration, in: 0.1...3).disabled(!settings.phaseMeter)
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
            Button("Default") { settings = AnalysisSettings() }
                .help("Restore all analysis settings to their defaults")
        }
        .padding(14)
        .frame(width: 350)
    }

    private func seconds(_ label: String, _ value: Binding<Double>, in range: ClosedRange<Double>) -> some View {
        Stepper(value: value, in: range, step: 0.1) {
            Text("\(label): \(value.wrappedValue.formatted(.number.precision(.fractionLength(1)))) s")
        }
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
