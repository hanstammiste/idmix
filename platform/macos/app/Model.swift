import Combine
import Foundation
import SwiftUI

// Command Line Tools omit SwiftUIMacros; use the existing property wrappers directly.
typealias LocalState<Value> = State<Value>

struct MixStrip: Decodable, Equatable, Identifiable, Sendable {
    struct Send: Decodable, Equatable, Sendable {
        let level: Double
        let pan: Double
        let muted: Bool
    }

    let input: Int
    let name: String
    let pairName: String
    let linked: Bool
    let present: Bool
    let solo: Bool
    let mixes: [Send]
    var id: Int { input }
}

struct EQInput: Decodable, Equatable, Identifiable, Sendable {
    struct Band: Decodable, Equatable, Sendable {
        var kind: Int
        var freq: Double
        var gainDb: Double
        var q: Double
        var enabled: Bool
    }
    struct Phase: Decodable, Equatable, Sendable {
        var enabled: Bool
        var polarity: Bool
        var degrees: Double
        var secondOrder: Bool
    }
    let input: Int
    let enabled: Bool
    let bands: [Band]
    let phase: Phase
    var id: Int { input }
}

private enum Scalar: Decodable, Equatable, Sendable {
    case flag(Bool)
    case number(Double)

    init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer()
        if let flag = try? value.decode(Bool.self) { self = .flag(flag) }
        else { self = .number(try value.decode(Double.self)) }
    }

    var number: Double {
        switch self {
        case .number(let value): value
        case .flag(let on): on ? 1 : 0
        }
    }
}

struct MapRouting: Decodable, Equatable, Sendable {
    let name: String
    let sends: [Double?]

    init(from decoder: Decoder) throws {
        var row = try decoder.unkeyedContainer()
        name = try row.decode(String.self)
        sends = try row.decode([Double?].self)
    }
}

private struct WireEvent: Decodable, Sendable {
    let type: String
    let message: String?
    let name: String?
    let names: [String]?
    let applied: Int?
    let remaining: Int?
    let demo: Bool?
    let writes: Bool?
    let firmware: String?
    let serial: String?
    let routing: [MapRouting]?
    let control: String?
    let value: Scalar?
    let display: String?
    let differences: [String]?
    let strips: [MixStrip]?
    let loopbackVirtual: Int?
    let eqInputs: [EQInput]?
    let inputs: [Double]?
    let mixes: [Double]?
    let outputs: [Double]?
}

private func handleEvent(_ bytes: UnsafePointer<UInt8>?, _ count: Int) {
    guard let bytes, count > 0 else { return }
    let decoder = JSONDecoder()
    decoder.keyDecodingStrategy = .convertFromSnakeCase
    guard let event = try? decoder.decode(WireEvent.self, from: Data(bytes: bytes, count: count)) else {
        DispatchQueue.main.async { IDMixModel.shared.failed("The device bridge sent invalid data.") }
        return
    }
    DispatchQueue.main.async { IDMixModel.shared.receive(event) }
}

@MainActor final class MeterChannel: ObservableObject {
    static let segments = 24
    @Published private(set) var lit = 0

    func update(_ db: Double) {
        let next = Int(((db + 60) / 60 * Double(Self.segments)).rounded(.up).clipped(to: 0...Double(Self.segments)))
        if lit != next { lit = next }
    }
}

/// The number beside the output meter: the level averaged over a chosen time.
@MainActor final class PeakAverage: ObservableObject {
    static let key = "peakAverage"
    /// Whole dBFS; -60 means silence.
    @Published private(set) var level = -60
    private var input = 0.0
    private var power = 0.0
    private var ticks = 0

    /// One meter period (1/25 s); `db` is nil when the meters did not change.
    func add(_ db: Double?) {
        if let db { input = db > -60 ? pow(10, min(0, db) / 10) : 0 }
        let seconds = IDMixModel.shared.defaults.object(forKey: Self.key) as? Double ?? 1
        power = seconds > 0 ? power + min(1, 0.04 / seconds) * (input - power) : input
        ticks += 1
        // An averaged number is redrawn five times a second, so it can be read.
        guard seconds == 0 || ticks % 5 == 0 else { return }
        let next = Int(max(-60, 10 * log10(max(power, 1e-9))).rounded())
        if next != level { level = next }
    }
}

@MainActor final class MeterStore {
    let inputs = (0..<18).map { _ in MeterChannel() }
    let mixes = (0..<8).map { _ in MeterChannel() }
    let outputs = (0..<6).map { _ in MeterChannel() }
    let history = MeterHistory()
    let peak = PeakAverage()
    let style = MeterStyle()

    func update(inputs incoming: [Double], mixes buses: [Double], outputs outs: [Double], alt: Bool = false) {
        history.update(mixes: buses, outputs: outs)
        let left = alt ? 2 : 0
        if outs.count > left + 1 { peak.add(max(outs[left], outs[left + 1])) }
        for (meter, db) in zip(inputs, incoming) { meter.update(db) }
        for (meter, db) in zip(mixes, buses) { meter.update(db) }
        for (meter, db) in zip(outputs, outs) { meter.update(db) }
    }
}

struct ModelNotice: Identifiable {
    let id = UUID()
    let title: String
    let message: String
    var releasesURL: URL?
}

struct SyncRequest: Identifiable {
    let id = UUID()
    let differences: [String]
}

@MainActor final class IDMixModel: ObservableObject {
    static let shared = IDMixModel()
    private static let demoDefaultsName = "io.github.idmix.native.demo.\(UUID().uuidString)"
    private static let demoDefaults = UserDefaults(suiteName: demoDefaultsName)!

    @Published private(set) var ready = false
    @Published private(set) var demo = ProcessInfo.processInfo.arguments.contains("--demo")
    let writesForced = ProcessInfo.processInfo.environment["IDMIX_ENABLE_WRITES"] == "1"
    @Published private(set) var writes = false
    @Published private(set) var allowChanges = false
    private static let allowChangesKey = "allowChanges"
    @Published private(set) var firmware = ""
    private(set) var serial = ""
    @Published private(set) var status = "Looking for an iD2 MK3…"
    @Published private(set) var strips: [MixStrip] = []
    @Published private(set) var routing: [MapRouting] = []
    @Published private(set) var phantomHold = 2.0
    @Published private(set) var connectionPreference = ConnectionPreference.ask
    @Published private(set) var eqInputs: [EQInput] = []
    @Published private(set) var loopbackVirtual = 12
    @Published private(set) var auditionSource: Int?
    @Published private var values: [String: Scalar] = [:]
    private var displays: [String: String] = [:]
    @Published var notice: ModelNotice?
    @Published var syncRequest: SyncRequest?
    @Published var presetDialog: PresetDialog?
    @Published var presetOverwrite: String?
    let meters = MeterStore()
    let smartGain = SmartGainState()

    enum PresetDialog: Identifiable {
        case save, open([String])
        var id: Int { switch self { case .save: 0; case .open: 1 } }
    }

    var defaults: UserDefaults { demo ? Self.demoDefaults : .standard }
    var editable: Bool { ready && writes }
    var presetReadable: Bool { ready && !demo }
    var presetWritable: Bool { editable && !demo }
    private var started = false
    private var metering = false
    private var consoleMeters = false
    private var detachedMeters = false

    private init() {}

    func setPhantomHold(_ seconds: Double) {
        phantomHold = min(10, max(0, (seconds * 10).rounded() / 10))
        defaults.set(phantomHold, forKey: "phantomHold")
    }

    func setConnectionPreference(_ preference: ConnectionPreference) {
        connectionPreference = preference
        defaults.set(preference.rawValue, forKey: "connectionPreference")
    }

    func setAllowChanges(_ allow: Bool) {
        guard !demo && !writesForced else { return }
        allowChanges = allow
        defaults.set(allow, forKey: Self.allowChangesKey)
    }

    func start() {
        guard !started else { return }
        if !demo {
            if writesForced {
                allowChanges = true
                writes = true
            } else {
                if let saved = defaults.object(forKey: Self.allowChangesKey) as? Bool {
                    allowChanges = saved
                } else {
                    setAllowChanges(WriteAccess.confirm(firstLaunch: true))
                }
                if allowChanges {
                    guard setenv("IDMIX_ENABLE_WRITES", "1", 1) == 0 else {
                        failed("Could not enable changes. Reopen idmix to try again.")
                        return
                    }
                    writes = true
                }
            }
        }
        started = idmix_start(demo, handleEvent)
        if started { send(["type": "metering", "enabled": metering, "history": consoleMeters]) }
        else { failed("Could not start the iD2 session.") }
    }

    func stop() {
        if demo { defaults.removePersistentDomain(forName: Self.demoDefaultsName) }
        guard started else { return }
        idmix_stop()
        started = false
    }

    // Window visibility and navigation suspend polling in Rust, not just drawing in Swift.
    func showMeters(_ show: Bool, detached: Bool = false) {
        if detached {
            guard detachedMeters != show else { return }
            detachedMeters = show
        } else {
            guard consoleMeters != show else { return }
            consoleMeters = show
            meters.history.setActive(show)
            if !show { audition(nil) }
        }
        metering = consoleMeters || detachedMeters
        if started { send(["type": "metering", "enabled": metering, "history": consoleMeters]) }
    }

    func number(_ control: String, default fallback: Double = 0) -> Double { values[control]?.number ?? fallback }
    func integer(_ control: String, default fallback: Int = 0) -> Int { Int(number(control, default: Double(fallback))) }
    func flag(_ control: String) -> Bool { number(control) != 0 }
    func display(_ control: String) -> String? { displays[control] }

    func hasValue(_ control: String) -> Bool { values[control] != nil }

    func setCompressorEnabled(_ control: String, on: Bool) {
        guard editable else { return }
        if on {
            let saved = defaults.double(forKey: control)
            set(control, saved > 0 && saved <= 1 ? saved : 1)
        } else {
            let mix = number(control)
            if mix > 0 { defaults.set(mix, forKey: control) }
            set(control, 0.0)
        }
    }

    func set(_ control: String, _ value: Bool) { setValue(control, value) }
    func set(_ control: String, _ value: Int) { setValue(control, value) }
    func set(_ control: String, _ value: Double) { setValue(control, value) }

    private func setValue(_ control: String, _ value: Any) {
        guard editable else { return }
        send(["type": "set", "control": control, "value": value])
    }

    func mix(_ mix: Int, _ input: Int, _ edit: String, _ value: Any) {
        guard editable else { return }
        send(["type": "mixer", "mix": mix, "input": input, "edit": edit, "value": value])
    }

    func link(_ pair: Int, enabled: Bool) {
        guard editable else { return }
        send(["type": "link", "pair": pair, "enabled": enabled])
    }

    func rename(_ pair: Int, input: Int?, name: String) {
        guard editable else { return }
        send(["type": "rename", "pair": pair, "input": (input as Any?) ?? NSNull(), "name": name])
    }

    func audition(_ source: Int?) {
        guard (editable || source == nil), auditionSource != source else { return }
        auditionSource = source
        send(["type": "audition", "source": (source as Any?) ?? NSNull()])
    }

    func eqOn(_ input: Int, enabled: Bool) {
        guard editable else { return }
        send(["type": "eq", "input": input, "edit": "on", "enabled": enabled])
    }

    func eqBand(_ input: Int, band: Int, settings: EQInput.Band) {
        guard editable else { return }
        send(["type": "eq", "input": input, "edit": "band", "band": band,
              "kind": settings.kind, "freq": settings.freq, "gain_db": settings.gainDb,
              "q": settings.q, "enabled": settings.enabled])
    }

    func resetEQBand(_ input: Int, band: Int) {
        guard editable else { return }
        send(["type": "eq", "input": input, "edit": "reset", "band": band])
    }

    func phase(_ input: Int, settings: EQInput.Phase) {
        guard editable else { return }
        send(["type": "phase", "input": input, "enabled": settings.enabled,
              "second_order": settings.secondOrder, "degrees": settings.degrees, "polarity": settings.polarity])
    }

    func setLoopback(source: Int) {
        guard editable else { return }
        send(["type": "loopback", "source": source])
    }

    func setLoopback(virtualPair: Int) {
        guard editable else { return }
        send(["type": "loopback_virtual", "source": virtualPair])
    }

    func checkForUpdates() async {
        notice = await checkLatestRelease()
    }

    func startDemo() { send(["type": "demo"]) }

    func sync(_ choice: String) {
        syncRequest = nil
        send(["type": "sync", "choice": choice])
    }

    func listPresets() { send(["type": "preset_list"]) }
    func savePreset(_ name: String, overwrite: Bool = false) { send(["type": "preset_save", "name": name, "overwrite": overwrite]) }
    func applyPreset(_ name: String) { send(["type": "preset_apply", "name": name]) }

    private func send(_ payload: [String: Any]) {
        guard started, let data = try? JSONSerialization.data(withJSONObject: payload), data.withUnsafeBytes({
            idmix_send($0.baseAddress?.assumingMemoryBound(to: UInt8.self), $0.count)
        }) else { failed("Could not send this change to the iD2 session."); return }
    }

    fileprivate func failed(_ message: String) {
        notice = .init(title: "idmix", message: message)
    }

    fileprivate func receive(_ event: WireEvent) {
        guard started else { return }
        switch event.type {
        case "connected":
            ready = false
            demo = event.demo ?? false
            writes = event.writes ?? false
            firmware = event.firmware ?? ""
            serial = demo ? "" : (event.serial ?? "")
            smartGain.reset()
            phantomHold = 2
            connectionPreference = .ask
            if let seconds = defaults.object(forKey: "phantomHold") as? Double, seconds.isFinite {
                phantomHold = min(10, max(0, seconds))
            }
            connectionPreference = defaults.string(forKey: "connectionPreference")
                .flatMap(ConnectionPreference.init(rawValue:)) ?? .ask
            meters.history.loadPreference()
            meters.style.loadPreference()
            values.removeAll(keepingCapacity: true)
            displays.removeAll(keepingCapacity: true)
            status = "Reading the iD2…"
        case "disconnected":
            ready = false
            firmware = ""
            serial = ""
            smartGain.reset()
            meters.history.clear()
            meters.update(inputs: [], mixes: Array(repeating: -128, count: 8), outputs: Array(repeating: -128, count: 6))
            auditionSource = nil
            syncRequest = nil
            status = event.message ?? "No iD2 MK3 connected"
        case "ready":
            status = demo ? "Demo · No hardware access" : (event.message ?? "iD2 MK3 connected")
            ready = true
            smartGain.receive("SgStatus", model: self)
        case "value":
            if let control = event.control, let value = event.value, values[control] != value {
                displays[control] = event.display
                values[control] = value
                if control.hasPrefix("Sg"), ready || control != "SgStatus" {
                    smartGain.receive(control, model: self)
                }
            }
        case "mixer":
            if let incoming = event.routing, incoming != routing { routing = incoming }
            if let incoming = event.strips, incoming != strips { strips = incoming }
            if let virtual = event.loopbackVirtual, virtual != loopbackVirtual { loopbackVirtual = virtual }
        case "eq":
            if let inputs = event.eqInputs, inputs != eqInputs { eqInputs = inputs }
        case "meters":
            if metering, let inputs = event.inputs, let mixes = event.mixes, var outputs = event.outputs {
                let alt = flag("AltSpeakers")
                let route = integer("Route(2)")
                // The hardware meter group has no independent ALT pair; use its routed mix.
                let mix: Int? = switch route {
                case 30: 2
                case 32: 4
                case 39, 41: switch integer("MonitorSource") { case 28: 0; case 30: 2; case 32: 4; default: nil }
                default: nil
                }
                if outputs.count >= 4 {
                    if alt && route == 41 { (outputs[2], outputs[3]) = (outputs[0], outputs[1]) }
                    else if let mix, mix + 1 < mixes.count { (outputs[2], outputs[3]) = (mixes[mix], mixes[mix + 1]) }
                    else { (outputs[2], outputs[3]) = (-128, -128) }
                }
                meters.update(inputs: inputs, mixes: mixes, outputs: outputs, alt: alt)
            }
        case "meter_tick":
            meters.history.repeatSample()
            meters.peak.add(nil)
        case "sync_needed":
            switch connectionPreference {
            case .fromDevice: sync(ConnectionPreference.fromDevice.rawValue)
            case .toDevice where writes: sync(ConnectionPreference.toDevice.rawValue)
            default: syncRequest = .init(differences: event.differences ?? [])
            }
        case "preset_list": presetDialog = .open(event.names ?? [])
        case "preset_saved": status = "Saved preset \(event.name ?? "")."
        case "preset_overwrite": presetOverwrite = event.name
        case "preset_applied":
            status = "Opened \(event.name ?? "preset") · \(event.applied ?? 0) settings applied"
            if let remaining = event.remaining, remaining > 0 { failed("The iD2 did not accept \(remaining) preset settings.") }
        case "error": failed(event.message ?? "The device operation failed.")
        default: break
        }
    }
}
