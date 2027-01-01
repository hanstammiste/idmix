import SwiftUI

struct DetachedMeters: View {
    @ObservedObject var model: IDMixModel
    @Environment(\.dismissWindow) private var dismissWindow

    var body: some View {
        Group {
            if model.ready { bars }
            else { ContentUnavailableView("No iD2 connected", systemImage: "hifispeaker.2") }
        }
        .toolbar {
            Button("Close & Dock", systemImage: "rectangle.portrait.and.arrow.right") {
                dismissWindow(id: "output-meters")
            }
        }
    }

    private var bars: some View {
            HStack(spacing: 18) {
                VStack(alignment: .trailing) {
                    Text("0")
                    Spacer()
                    Text("−18")
                    Spacer()
                    Text("−60")
                }
                .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                .padding(.bottom, 40)
                ForEach(OutputPair.all) { pair in
                    VStack(spacing: 8) {
                        HStack(spacing: 4) {
                            ForEach(0..<2, id: \.self) { side in
                                VStack(spacing: 4) {
                                    LevelMeter(channel: model.meters.outputs[pair.left + side], width: 23)
                                    Text(side == 0 ? "L" : "R").font(.caption2).foregroundStyle(.secondary)
                                }
                            }
                        }
                        Label(pair.title, systemImage: pair.icon)
                            .font(.callout.weight(.medium))
                            .fixedSize()
                    }
                    .frame(maxWidth: .infinity)
                    .accessibilityElement(children: .contain)
                }
            }
            .padding(22)
    }
}

struct AboutPanel: View {
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("idmix").font(.largeTitle.weight(.semibold)).accessibilityAddTraits(.isHeader)
            if let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String {
                Text("Version \(version)").foregroundStyle(.secondary)
            }
            Text("Unofficial control panel for the Audient iD2 MK3. Not affiliated with Audient. Other models are untested.")
                .fixedSize(horizontal: false, vertical: true)
            Text("Developed by hanstammiste · GPL-3.0-or-later").font(.callout).foregroundStyle(.secondary)
            HStack {
                if let url = URL(string: "https://github.com/hanstammiste/idmix") { Link("Project on GitHub", destination: url) }
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.defaultAction)
            }
        }
        .padding(24)
        .frame(width: 380)
    }
}
