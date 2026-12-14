// Produce app icon resources directly from the console's vector mark.
import AppKit

let source = URL(fileURLWithPath: CommandLine.arguments[1])
let output = URL(fileURLWithPath: CommandLine.arguments[2])
guard let mark = NSImage(contentsOf: source) else { fatalError("Missing Agent OS mark") }
for size in [16, 32, 128, 256, 512] {
    for scale in [1,2] {
        let n = size * scale
        let image = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: n, pixelsHigh: n, bitsPerSample: 8,
            samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 0)!
        let rect = NSRect(x: 0, y: 0, width: n, height: n)
        let d = CGFloat(n)
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: image)
        let tile = NSBezierPath(roundedRect: rect.insetBy(dx: d*0.055, dy: d*0.055),
                                xRadius: d*0.19, yRadius: d*0.19)
        let top = NSColor(srgbRed: 36/255, green: 74/255, blue: 87/255, alpha: 1)
        let base = NSColor(srgbRed: 10/255, green: 24/255, blue: 42/255, alpha: 1)
        NSGradient(starting: top, ending: base)!.draw(in: tile, angle: -72)
        NSColor.white.withAlphaComponent(0.16).setStroke()
        tile.lineWidth = max(0.6, d * 0.008)
        tile.stroke()
        let inset = d * (size <= 32 ? 0.17 : 0.19)
        mark.draw(in: rect.insetBy(dx: inset, dy: inset))
        NSGraphicsContext.restoreGraphicsState()
        let suffix = scale == 1 ? "" : "@2x"
        try image.representation(using: .png, properties: [:])!.write(to:
            output.appendingPathComponent("icon_\(size)x\(size)\(suffix).png"))
    }
}
