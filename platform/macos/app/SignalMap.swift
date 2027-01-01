import SwiftUI

enum SignalTarget: Equatable {
    case mix(Mix, pair: Int?)
    case output(Int)
    case monitor

    var selectedMix: Mix {
        if case .mix(let mix, _) = self { return mix }
        return .main
    }
}

struct SignalMap: View {
    @ObservedObject var model: IDMixModel
    let open: (SignalTarget) -> Void

    private let top: CGFloat = 48
    private let row: CGFloat = 40

    private struct Source: Identifiable {
        let id: Int
        let name: String
        let sends: [Double?]
        var live: Bool { sends.contains { $0 != nil } }
    }

    private struct Destination: Identifiable {
        let id: Int
        let title: String
        let routes: [Int]
        let detail: String
    }

    var body: some View {
        let sources = zip(model.strips.lazy.filter { $0.present && $0.input.isMultiple(of: 2) }, model.routing).map {
            Source(id: $0.0.input / 2, name: $0.1.name, sends: $0.1.sends)
        }
        let destinations = OutputPair.all.map { pair in
            let left = model.integer("Route(\(pair.left))"), right = model.integer("Route(\(pair.right))")
            let route = right == left + 1 ? pair.title(for: left, stereo: true)
                : "L: \(pair.title(for: left, stereo: false)) / R: \(pair.title(for: right, stereo: false))"
            let detail = pair.id == 2 ? "\(route) · \(decibels(model.number("OutVolume(4)")))" : route
            return Destination(id: pair.id, title: pair.title, routes: [left, right], detail: detail)
        } + [Destination(id: 3, title: "Loopback", routes: [model.integer("Route(6)"), model.integer("Route(7)")],
                         detail: model.display("Route(6)") ?? "To the computer")]
        let live = Mix.allCases.map { mix in sources.contains { $0.sends[mix.rawValue] != nil } }
        let monitor = model.auditionSource ?? model.integer("MonitorSource", default: 28)
        let monitorState = model.flag("GlobalMuteActive") || model.flag("MonitorMute") ? " · Muted" : model.flag("Dim") ? " · Dimmed" : ""
        let height = top + CGFloat(max(sources.count, 8)) * row + 12

        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline, spacing: 16) {
                Text("Signal map").font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader)
                Text("Filled sends carry signal. Select a station to open its controls in Console.")
                    .font(.callout).foregroundStyle(.secondary)
            }
            ScrollView {
                GeometryReader { proxy in
                    let width = proxy.size.width
                    let sourceEnd = width * 0.19
                    let mixX = width * 0.49
                    let levelX = width * 0.69
                    let destX = width * 0.82
                    let sendX: (Int) -> CGFloat = { sourceEnd + width * (0.054 + 0.055 * CGFloat($0)) }
                    let mixY: (Int) -> CGFloat = { top + 16 + CGFloat($0) * row * 2 }
                    let sourceY: (Int) -> CGFloat = { top + CGFloat($0) * row }

                    ZStack(alignment: .topLeading) {
                        Canvas { context, _ in
                            func line(_ points: [CGPoint], _ color: Color, _ thickness: CGFloat) {
                                var path = Path()
                                path.addLines(points)
                                context.stroke(path, with: .color(color), style: StrokeStyle(lineWidth: thickness, lineCap: .round, lineJoin: .round))
                            }
                            func path(_ from: CGPoint, _ to: CGPoint, _ color: Color, _ active: Bool, via bend: CGFloat) {
                                line([from, .init(x: bend - 12, y: from.y), .init(x: bend + 12, y: to.y), to],
                                     color.opacity(active ? 0.85 : 0.24), active ? 4 : 1.5)
                            }
                            func bus(_ index: Int) -> (CGPoint, Color, Bool) {
                                (.init(x: mixX, y: mixY(index)), Mix.allCases[index].tint, live[index])
                            }
                            func computer(_ index: Int) -> (CGPoint, Color, Bool) {
                                let index = sources.firstIndex { $0.id == index + 5 }
                                return (.init(x: sourceEnd, y: index.map(sourceY) ?? top), .secondary, index != nil)
                            }
                            let monitorStation = CGPoint(x: levelX, y: mixY(0))
                            let monitorIn = switch monitor {
                            case 30: bus(1)
                            case 32: bus(2)
                            case 12, 13: computer(0)
                            default: bus(0)
                            }

                            for (i, _) in sources.enumerated() {
                                line([.init(x: sourceEnd, y: sourceY(i)), .init(x: sendX(3), y: sourceY(i))], .secondary.opacity(0.18), 1)
                            }
                            for mix in Mix.allCases.reversed() {
                                let m = mix.rawValue, x = sendX(m)
                                let ys = sources.enumerated().compactMap { $0.element.sends[m] == nil ? nil : sourceY($0.offset) }
                                line([.init(x: x, y: top), .init(x: x, y: sourceY(max(0, sources.count - 1)))], .secondary.opacity(0.18), 1)
                                if let first = ys.first, let last = ys.last {
                                    let y = mixY(m)
                                    let tint = mix.tint.opacity(0.82)
                                    line([.init(x: x, y: min(first, y)), .init(x: x, y: max(last, y))], tint, 3.5)
                                    for send in ys { line([.init(x: sourceEnd, y: send), .init(x: x, y: send)], tint, 3.5) }
                                    line([.init(x: x, y: y), .init(x: mixX, y: y)], tint, 4)
                                }
                            }
                            path(monitorIn.0, monitorStation, monitorIn.1, monitorIn.2, via: levelX - 56)
                            for destination in destinations {
                                let ends = destination.routes.map { route in
                                    switch route {
                                    case 39...44: (monitorStation, monitorIn.1, monitorIn.2)
                                    case 30, 31: bus(1)
                                    case 32, 33: bus(2)
                                    case 12...17: computer((route - 12) / 2)
                                    default: (CGPoint(x: levelX, y: mixY(destination.id)), Color.secondary, false)
                                    }
                                }
                                for (side, start) in ends.enumerated() {
                                    if side == 1 && start.0 == ends[0].0 { break }
                                    let offset: CGFloat = ends[0].0 == ends[1].0 ? 0 : (side == 0 ? -3 : 3)
                                    let end = CGPoint(x: destX, y: mixY(destination.id) + offset)
                                    path(start.0, end, start.1, start.2, via: destX - 36 - CGFloat(destination.id * 7 + side * 4))
                                }
                            }
                        }
                        .accessibilityHidden(true)
                        .allowsHitTesting(false)

                        heading("Sources", at: width * 0.09)
                        heading("Sends", at: sendX(1) + (sendX(2) - sendX(1)) / 2)
                        heading("Mixes", at: mixX)
                        heading("Level", at: levelX)
                        heading("Destinations", at: destX + width * 0.08)
                        ForEach(Array(sources.enumerated()), id: \.element.id) { index, source in
                            Button { open(.mix(.main, pair: source.id)) } label: {
                                HStack(spacing: 8) {
                                    Text(source.name).lineLimit(1).font(.callout.weight(.medium))
                                    Spacer(minLength: 0)
                                    Image(systemName: source.live ? "circle.inset.filled" : "circle")
                                        .foregroundStyle(.secondary).accessibilityHidden(true)
                                }
                                .frame(width: sourceEnd - 18, height: 28)
                                .contentShape(.rect)
                            }
                            .buttonStyle(.plain)
                            .help("Open \(source.name) in Main Mix")
                            .position(x: (sourceEnd + 4) / 2, y: sourceY(index))
                            ForEach(Mix.allCases, id: \.self) { mix in
                                if mix != .reverb || source.id < 8 {
                                    let level = source.sends[mix.rawValue]
                                    Button { open(.mix(mix, pair: source.id)) } label: {
                                        HStack(spacing: 2) {
                                            Image(systemName: level == nil ? "circle" : "circle.fill")
                                                .font(.system(size: level == nil ? 7 : 10))
                                                .foregroundStyle(mix.tint)
                                            if let level {
                                                Text(level.formatted(.number.precision(.fractionLength(0))))
                                                    .font(.system(size: 9).monospacedDigit())
                                                    .padding(.horizontal, 2)
                                                    .background(.regularMaterial, in: .rect(cornerRadius: 2))
                                            }
                                        }
                                        .frame(width: 42, height: 28, alignment: .leading)
                                        .contentShape(.rect)
                                    }
                                    .buttonStyle(.plain)
                                    .position(x: sendX(mix.rawValue) + 16, y: sourceY(index))
                                    .accessibilityLabel("\(source.name) to \(mix.title)")
                                    .accessibilityValue(level.map(decibels) ?? "No send")
                                    .help("\(source.name) to \(mix.title) · \(level.map(decibels) ?? "No send")")
                                }
                            }
                        }
                        ForEach(Mix.allCases, id: \.self) { mix in
                            Button(mix == .reverb ? "Comfort Reverb" : mix.title) { open(.mix(mix, pair: nil)) }
                                .buttonStyle(.bordered)
                                .tint(live[mix.rawValue] ? mix.tint : nil)
                                .position(x: mixX, y: mixY(mix.rawValue))
                                .help("Open \(mix.title) in Console")
                        }
                        Button { open(.monitor) } label: {
                            VStack(spacing: 2) {
                                Text(decibels(model.number("MonitorVolume"))).monospacedDigit()
                                Text("Monitor\(monitorState)").font(.caption2).foregroundStyle(.secondary)
                            }
                            .padding(3)
                        }
                        .buttonStyle(.bordered)
                        .position(x: levelX, y: mixY(0))
                        .help("Open monitor controls")
                        ForEach(destinations) { destination in
                            Button { open(.output(destination.id)) } label: {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(destination.title).font(.callout.weight(.semibold))
                                    Text(destination.detail).font(.caption2).foregroundStyle(.secondary).lineLimit(2)
                                }
                                .frame(width: width * 0.165, alignment: .leading)
                            }
                            .buttonStyle(.bordered)
                            .position(x: destX + width * 0.08, y: mixY(destination.id))
                            .help(destination.detail)
                        }
                    }
                }
                .frame(height: height)
            }
            .padding(.horizontal, 14)
            .background(.regularMaterial, in: .rect(cornerRadius: 15))
        }
        .padding(20)
    }

    private func heading(_ title: String, at x: CGFloat) -> some View {
        Text(title).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
            .position(x: x, y: 17)
            .accessibilityAddTraits(.isHeader)
    }
}
