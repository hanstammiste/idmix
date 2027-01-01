import SwiftUI

struct RouteSource: Identifiable {
    let title: String
    let id: Int
    var direct: Bool { (12...17).contains(id) }
}

struct OutputPair: Identifiable {
    let id: Int
    let title: String
    let icon: String
    let sources: [RouteSource]

    var left: Int { id * 2 }
    var right: Int { left + 1 }
    var volumeControls: [Int] { id == 2 ? [left] : [left, right] }

    static let all: [Self] = [
        .init(id: 0, title: "Main", icon: "hifispeaker.2", sources: sources([("Main Mix", 39), ("ALT", 41), ("Mix A", 30), ("Mix B", 32), ("Virtual Thru 1+2", 12)])),
        .init(id: 1, title: "ALT", icon: "hifispeaker", sources: sources([("Main Mix", 39), ("ALT", 41), ("Mix A", 30), ("Mix B", 32), ("Virtual Thru 3+4", 14)])),
        .init(id: 2, title: "Phones", icon: "headphones", sources: sources([("Main Mix", 43), ("Mix A", 30), ("Mix B", 32), ("Host 1+2 (direct)", 12), ("Virtual Thru 5+6", 16)]))
    ]

    private static func sources(_ items: [(String, Int)]) -> [RouteSource] {
        items.map { .init(title: $0.0, id: $0.1) }
    }

    func title(for source: Int, stereo: Bool) -> String {
        if let route = sources.first(where: { $0.id == source }) {
            return stereo ? route.title : "\(route.title) · L"
        }
        if !stereo, let route = sources.first(where: { $0.id + 1 == source }) {
            return "\(route.title) · R"
        }
        return "Source \(source)"
    }
}

struct Outputs: View {
    let model: IDMixModel
    var target: SignalTarget? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Outputs").font(.title3.weight(.semibold)).accessibilityAddTraits(.isHeader)
            HStack(spacing: 0) {
                ForEach(OutputPair.all) { pair in
                    if pair.id > 0 { Divider().padding(.vertical, 12) }
                    OutputStrip(model: model, pair: pair)
                        .overlay { highlight(pair.id) }
                }
                ForEach([Mix.a, Mix.b], id: \.self) { mix in
                    Divider().padding(.vertical, 12)
                    MixMasterStrip(model: model, mix: mix)
                }
                Divider().padding(.vertical, 12)
                LoopbackStrip(model: model)
                    .overlay { highlight(3) }
            }
            .frame(height: 236)
            .background(.regularMaterial, in: .rect(cornerRadius: 15))
        }
    }

    private func highlight(_ output: Int) -> some View {
        RoundedRectangle(cornerRadius: 8)
            .strokeBorder(Color.accentColor.opacity(target == .output(output) ? 0.6 : 0), lineWidth: 2)
            .allowsHitTesting(false)
    }
}

private struct LoopbackStrip: View {
    @ObservedObject var model: IDMixModel

    private var usesVirtual: Bool { (12...16).contains(model.integer("Route(6)")) }

    var body: some View {
        VStack(alignment: .leading, spacing: 7) {
            Label("Loopback", systemImage: "arrow.trianglehead.clockwise").font(.callout.weight(.semibold))
            Picker("Loopback source", selection: Binding {
                usesVirtual ? 0 : model.integer("Route(6)")
            } set: { model.setLoopback(source: $0) }) {
                Text("Main Mix").tag(39)
                Text("Mix A").tag(30)
                Text("Mix B").tag(32)
                Text("Virtual Thru").tag(0)
                if ![30, 32, 39].contains(model.integer("Route(6)")) && !usesVirtual {
                    Text("Other (\(model.integer("Route(6)")))").tag(model.integer("Route(6)"))
                }
            }
            .labelsHidden()
            Picker("Virtual pair", selection: Binding { model.loopbackVirtual } set: { model.setLoopback(virtualPair: $0) }) {
                Text("Virtual 1+2").tag(12)
                Text("Virtual 3+4").tag(14)
                Text("Virtual 5+6").tag(16)
            }
            .labelsHidden()
            .help("Remembered even while a mix feeds Loopback. To avoid feedback, do not send captured Loopback audio back into its source.")
        }
        .controlSize(.small)
        .disabled(!model.editable)
        .padding(.horizontal, 12)
        .frame(minWidth: 119, maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
    }
}

private struct MixMasterStrip: View {
    @ObservedObject var model: IDMixModel
    let mix: Mix
    @LocalState private var accessibleAudition: Task<Void, Never>?
    @GestureState private var holding = false
    @FocusState private var focused: Bool

    private var channel: Int { mix.rawValue * 2 }
    private var level: Binding<Double> {
        Binding { model.number("MixMaster(\(channel))", default: -128) } set: { db in
            model.set("MixMaster(\(channel))", db)
            model.set("MixMaster(\(channel + 1))", db)
        }
    }

    var body: some View {
        OutputColumn(title: mix.title, icon: "slider.horizontal.3") {
            Text("Mix master").font(.caption).foregroundStyle(.secondary)
        } fader: {
            FaderColumn(level: level, label: "\(mix.title) master level", max: 0, tint: mix.tint) {
                HStack(spacing: 2) {
                    LevelMeter(channel: model.meters.mixes[channel])
                    LevelMeter(channel: model.meters.mixes[channel + 1])
                }
            }
            .disabled(!model.editable)
        } key: {
            Text("Solo").font(.caption.weight(.semibold))
                .foregroundStyle(model.auditionSource == mix.audition ? Color.white : Color.primary)
                .padding(.horizontal, 12)
                .padding(.vertical, 5)
                .background(model.auditionSource == mix.audition ? AnyShapeStyle(mix.tint) : AnyShapeStyle(.primary.opacity(0.09)),
                            in: .rect(cornerRadius: 7))
                .contentShape(.rect)
                .gesture(DragGesture(minimumDistance: 0).updating($holding) { _, state, _ in state = true })
                .onChange(of: holding) { _, pressed in
                    if pressed { accessibleAudition?.cancel() }
                    model.audition(pressed ? mix.audition : nil)
                }
                .focusable(interactions: .activate)
                .focused($focused)
                .onKeyPress(.space, phases: [.down, .up]) { press in
                    model.audition(press.phase == .down ? mix.audition : nil)
                    return .handled
                }
                .onChange(of: focused) { _, active in
                    if !active && model.auditionSource == mix.audition {
                        accessibleAudition?.cancel()
                        model.audition(nil)
                    }
                }
                .accessibilityLabel("Hold to hear \(mix.title) on the monitors")
                .accessibilityAddTraits(.isButton)
                .accessibilityAction {
                    accessibleAudition?.cancel()
                    model.audition(mix.audition)
                    accessibleAudition = Task { @MainActor in
                        do { try await Task.sleep(for: .seconds(1)) } catch { return }
                        model.audition(nil)
                    }
                }
                .help("Hold to hear \(mix.title) on the monitors")
                .disabled(!model.editable)
        }
        .onDisappear { accessibleAudition?.cancel(); model.audition(nil) }
    }
}

/// Title, source, fader and key on the same rows in every column, so the faders line up.
private struct OutputColumn<Source: View, Level: View, Key: View>: View {
    let title: String
    let icon: String
    @ViewBuilder let source: () -> Source
    @ViewBuilder let fader: () -> Level
    @ViewBuilder let key: () -> Key

    var body: some View {
        VStack(spacing: 6) {
            Label(title, systemImage: icon)
                .font(.callout.weight(.semibold))
                .fixedSize()
                .frame(height: 18)
            source().frame(height: 22)
            fader()
            key().frame(height: 26)
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

private struct OutputStrip: View {
    @ObservedObject var model: IDMixModel
    let pair: OutputPair
    @LocalState private var separate: Bool?
    @LocalState private var confirmation: Change?

    private struct Change {
        let source: RouteSource
        let side: Int?
    }

    private var left: Int { model.integer("Route(\(pair.left))") }
    private var right: Int { model.integer("Route(\(pair.right))") }
    private var level: Binding<Double> {
        Binding { model.number("OutVolume(\(pair.left))", default: -128) } set: { db in
            for channel in pair.volumeControls { model.set("OutVolume(\(channel))", db.rounded()) }
        }
    }

    private var stereoTitle: String {
        right == left + 1 ? pair.title(for: left, stereo: true) : "Separate L/R"
    }

    var body: some View {
        OutputColumn(title: pair.title, icon: pair.icon) {
            routing.controlSize(.small)
        } fader: {
            FaderColumn(level: level, label: "\(pair.title) level", max: 0, tint: .accentColor, step: 1) {
                HStack(spacing: 2) {
                    LevelMeter(channel: model.meters.outputs[pair.left])
                    LevelMeter(channel: model.meters.outputs[pair.right])
                }
            }
            .disabled(!model.editable)
        } key: {
            let muted = model.flag("OutMute(\(pair.left))")
            Button {
                for channel in pair.volumeControls { model.set("OutMute(\(channel))", !muted) }
            } label: {
                Label("Mute", systemImage: muted ? "speaker.slash.fill" : "speaker.slash")
                    .font(.caption.weight(.semibold))
            }
            .buttonStyle(KeyStyle(on: muted, tint: .red))
            .accessibilityLabel("\(pair.title) mute")
            .accessibilityAddTraits(muted ? .isSelected : [])
            .disabled(!model.editable)
        }
        .alert("Enable direct playback?", isPresented: Binding(
            get: { confirmation != nil }, set: { if !$0 { confirmation = nil } }
        ), presenting: confirmation) { change in
            Button("Cancel", role: .cancel) {}
            Button("Enable \(change.source.title)") { apply(change) }
        } message: { _ in
            Text("Direct computer playback bypasses the monitor level and listening controls and may be unexpectedly loud. Lower the playback level before continuing.")
        }
    }

    @ViewBuilder private var routing: some View {
        if separate ?? (right != left + 1) {
            Menu("L / R") {
                sideMenu("Left", destination: pair.left, code: left)
                sideMenu("Right", destination: pair.right, code: right)
                Divider()
                Button("Stereo Routing") { separate = false }
            }
            .accessibilityLabel("\(pair.title) separate routing")
            .help("Left: \(pair.title(for: left, stereo: false)) · Right: \(pair.title(for: right, stereo: false))")
        } else {
            Menu(stereoTitle) {
                ForEach(pair.sources) { source in
                    routeButton(source.title, selected: left == source.id && right == source.id + 1) {
                        select(source, side: nil)
                    }
                }
                Divider()
                Button("Route L and R Separately") { separate = true }
            }
            .accessibilityLabel("\(pair.title) source")
        }
    }

    private func sideMenu(_ label: String, destination: Int, code: Int) -> some View {
        Menu("\(label): \(pair.title(for: code, stereo: false))") {
            ForEach(pair.sources) { source in
                ForEach(0..<2, id: \.self) { side in
                    let channel = RouteSource(title: source.title, id: source.id + side)
                    routeButton("\(source.title) · \(side == 0 ? "L" : "R")", selected: code == channel.id) {
                        select(channel, side: destination)
                    }
                }
            }
        }
    }

    private func routeButton(_ label: String, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            if selected { Label(label, systemImage: "checkmark") } else { Text(label) }
        }
        .disabled(!model.editable)
    }

    private func select(_ source: RouteSource, side: Int?) {
        if let side {
            guard model.integer("Route(\(side))") != source.id else { return }
        } else {
            guard left != source.id || right != source.id + 1 else { return }
        }
        let change = Change(source: source, side: side)
        if source.direct { confirmation = change }
        else { apply(change) }
    }

    private func apply(_ change: Change) {
        if let side = change.side { model.set("Route(\(side))", change.source.id) }
        else {
            model.set("Route(\(pair.left))", change.source.id)
            model.set("Route(\(pair.right))", change.source.id + 1)
        }
    }
}
