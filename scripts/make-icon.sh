#!/bin/sh
# Rebuilds assets/Tada.icns from assets/tada-icon.svg.
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
cd "$here"

svg="assets/tada-icon.svg"
out="assets/Tada.icns"
iconset="target/Tada.iconset"
swift_src="target/make-icon.swift"

rm -rf "$iconset"
mkdir -p "$iconset"

cat > "$swift_src" <<'SWIFT'
import AppKit

let args = CommandLine.arguments
guard args.count == 3 else { fatalError("usage: make-icon.swift <svg> <iconset>") }
let svgPath = args[1]
let iconsetPath = args[2]

guard let image = NSImage(contentsOfFile: svgPath) else { fatalError("cannot read \(svgPath)") }

let targets: [(String, Int)] = [
    ("icon_16x16", 16), ("icon_16x16@2x", 32),
    ("icon_32x32", 32), ("icon_32x32@2x", 64),
    ("icon_128x128", 128), ("icon_128x128@2x", 256),
    ("icon_256x256", 256), ("icon_256x256@2x", 512),
    ("icon_512x512", 512), ("icon_512x512@2x", 1024),
]

// The drawing's tile spans 896 of 1024 points; macOS expects 824, so the whole
// drawing is scaled about its centre and the background stays transparent.
let scale = 824.0 / 896.0

for (name, pixels) in targets {
    let size = CGFloat(pixels)
    guard let context = CGContext(
        data: nil, width: pixels, height: pixels, bitsPerComponent: 8, bytesPerRow: 0,
        space: CGColorSpaceCreateDeviceRGB(),
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
    ) else { fatalError("cannot make a \(pixels)px context") }
    context.clear(CGRect(x: 0, y: 0, width: size, height: size))
    context.setShouldAntialias(true)
    context.interpolationQuality = .high

    // Each size is drawn from the vector, never scaled down from one bitmap.
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: false)
    context.translateBy(x: size / 2, y: size / 2)
    context.scaleBy(x: size * scale / 1024, y: size * scale / 1024)
    context.translateBy(x: -512, y: -512)
    image.draw(in: NSRect(x: 0, y: 0, width: 1024, height: 1024))
    NSGraphicsContext.restoreGraphicsState()

    guard let cgImage = context.makeImage() else { fatalError("cannot snapshot \(name)") }
    let rep = NSBitmapImageRep(cgImage: cgImage)
    guard let png = rep.representation(using: .png, properties: [:]) else {
        fatalError("cannot encode \(name)")
    }
    try png.write(to: URL(fileURLWithPath: "\(iconsetPath)/\(name).png"))
}
SWIFT

swift "$swift_src" "$svg" "$iconset"
iconutil -c icns "$iconset" -o "$out"
printf 'Built %s\n' "$out"
