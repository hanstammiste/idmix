import SwiftUI

struct PresetCommands: Commands {
    @ObservedObject var model: IDMixModel

    var body: some Commands {
        CommandGroup(after: .newItem) {
            Button("Open Mixer Preset…", action: model.listPresets)
                .keyboardShortcut("o")
                .disabled(!model.presetWritable)
            Button("Save Mixer Preset…") { model.presetDialog = .save }
                .keyboardShortcut("s")
                .disabled(!model.presetReadable)
        }
    }
}

struct PresetSheet: View {
    let model: IDMixModel
    let dialog: IDMixModel.PresetDialog
    @LocalState private var name = ""
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            switch dialog {
            case .save:
                Text("Save Mixer Preset").font(.title2.weight(.semibold))
                TextField("Preset name", text: $name)
                footer("Save", disabled: name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty) { model.savePreset(name) }
            case .open(let names):
                Text("Open Mixer Preset").font(.title2.weight(.semibold))
                if names.isEmpty {
                    Text("There are no saved mixer presets.").foregroundStyle(.secondary)
                } else {
                    List(names, id: \.self, selection: $name) { name in Text(name).tag(name) }
                        .frame(height: 180)
                }
                footer("Open", disabled: name.isEmpty) { model.applyPreset(name) }
            }
        }
        .padding(24)
        .frame(width: 420)
    }

    private func footer(_ title: String, disabled: Bool, action: @escaping () -> Void) -> some View {
        HStack {
            Spacer()
            Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
            Button(title) { dismiss(); action() }.keyboardShortcut(.defaultAction).disabled(disabled)
        }
    }
}
