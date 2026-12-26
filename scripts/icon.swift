import AppKit

let logo = NSImage(byReferencing: URL(fileURLWithPath: "ui/icons/mark.svg"))
precondition(logo.isValid, "Cannot load Onda SVG")
for points in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let n = points * scale
        let image = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: n, pixelsHigh: n, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        let context = NSGraphicsContext(bitmapImageRep: image)!
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = context
        let ratio = CGFloat(n) / 156
        context.cgContext.scaleBy(x: ratio, y: ratio)
        context.cgContext.translateBy(x: 14, y: 14)
        logo.draw(in: NSRect(x: 0, y: 0, width: 128, height: 128))
        NSGraphicsContext.restoreGraphicsState()
        let suffix = scale == 2 ? "@2x" : ""
        let path = "target/Onda.iconset/icon_\(points)x\(points)\(suffix).png"
        try image.representation(using:.png,properties:[:])!.write(to:URL(fileURLWithPath:path))
    }
}
