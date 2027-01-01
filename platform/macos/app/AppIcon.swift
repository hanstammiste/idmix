import AppKit

/// The top of an iD interface: a black glass knob ringed by level slits, open at the bottom.
func appIcon(dark: Bool) -> NSImage {
    NSImage(size: NSSize(width: 1024, height: 1024), flipped: false) { _ in
        func grey(_ white: CGFloat, _ alpha: CGFloat = 1) -> NSColor { NSColor(white: white, alpha: alpha) }
        let tile = NSBezierPath(roundedRect: NSRect(x: 100, y: 100, width: 824, height: 824), xRadius: 186, yRadius: 186)
        NSGradient(colors: dark ? [grey(0.24), grey(0.09)] : [grey(0.99), grey(0.80)])!.draw(in: tile, angle: -90)
        grey(1, dark ? 0.16 : 0.9).setStroke()
        tile.lineWidth = 4
        tile.stroke()

        let centre = NSPoint(x: 512, y: 496)
        let slits = 15
        for i in 0..<slits {
            let angle = (225 - 270 * CGFloat(i) / CGFloat(slits - 1)) * .pi / 180
            let slit = NSBezierPath()
            slit.move(to: NSPoint(x: centre.x + 238 * cos(angle), y: centre.y + 238 * sin(angle)))
            slit.line(to: NSPoint(x: centre.x + 322 * cos(angle), y: centre.y + 322 * sin(angle)))
            slit.lineWidth = 44
            slit.lineCapStyle = .round
            let lit = i < 10
            (dark ? grey(lit ? 0.96 : 0.42) : grey(lit ? 0.07 : 0.55)).setStroke()
            slit.stroke()
        }

        let knob = NSRect(x: centre.x - 162, y: centre.y - 162, width: 324, height: 324)
        let disc = NSBezierPath(ovalIn: knob)
        // A faint contact shadow, below the knob only.
        NSGradient(colors: [grey(0, 0.28), grey(0, 0)])!
            .draw(in: NSBezierPath(ovalIn: knob.insetBy(dx: -18, dy: -18).offsetBy(dx: 0, dy: -20)), relativeCenterPosition: .zero)
        grey(0.04).setFill()
        disc.fill()
        NSGradient(colors: [grey(0.28), grey(0.02)])!.draw(in: disc, angle: -90)
        // Glass: a soft reflection over the upper half and a bright rim.
        NSGraphicsContext.saveGraphicsState()
        disc.addClip()
        NSGradient(colors: [grey(1, 0.34), grey(1, 0.02)])!
            .draw(in: NSBezierPath(ovalIn: NSRect(x: centre.x - 128, y: centre.y + 14, width: 256, height: 138)), angle: -90)
        NSGraphicsContext.restoreGraphicsState()
        let rim = NSBezierPath(ovalIn: knob.insetBy(dx: 3, dy: 3))
        rim.lineWidth = 5
        grey(1, 0.28).setStroke()
        rim.stroke()
        return true
    }
}

/// Renders the bundle's iconset (light design) for `iconutil`; run by build.sh.
func writeIconset(_ directory: String) throws {
    let image = appIcon(dark: false)
    for points in [16, 32, 128, 256, 512] {
        for scale in [1, 2] {
            let pixels = points * scale
            guard let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: pixels, pixelsHigh: pixels, bitsPerSample: 8,
                                             samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
                                             bytesPerRow: 0, bitsPerPixel: 0) else { throw CocoaError(.fileWriteUnknown) }
            NSGraphicsContext.saveGraphicsState()
            NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
            image.draw(in: NSRect(x: 0, y: 0, width: pixels, height: pixels))
            NSGraphicsContext.restoreGraphicsState()
            let name = "icon_\(points)x\(points)\(scale == 2 ? "@2x" : "").png"
            try rep.representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath: directory).appendingPathComponent(name))
        }
    }
}
