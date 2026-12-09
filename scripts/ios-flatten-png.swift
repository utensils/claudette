// Flattens PNGs in place onto an opaque background colour and writes them
// without an alpha channel. App Store Connect rejects an app icon that has
// one (ITMS-90717), and `tauri icon` writes RGBA even with --ios-color.
// Used by scripts/ios-sim.sh; runs with the Swift that ships with Xcode.
//
// Usage: xcrun swift scripts/ios-flatten-png.swift '#rrggbb' <file.png>...
import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data("ios-flatten-png: \(message)\n".utf8))
    exit(1)
}

let args = CommandLine.arguments.dropFirst()
guard let hex = args.first, args.count >= 2,
      hex.count == 7, hex.hasPrefix("#"),
      let rgb = UInt32(hex.dropFirst(), radix: 16)
else { fail("usage: ios-flatten-png.swift '#rrggbb' <file.png>...") }
let background = CGColor(
    srgbRed: CGFloat((rgb >> 16) & 0xff) / 255,
    green: CGFloat((rgb >> 8) & 0xff) / 255,
    blue: CGFloat(rgb & 0xff) / 255,
    alpha: 1)

for path in args.dropFirst() {
    let url = URL(fileURLWithPath: path)
    guard let source = CGImageSourceCreateWithURL(url as CFURL, nil),
          let image = CGImageSourceCreateImageAtIndex(source, 0, nil)
    else { fail("cannot read \(path)") }
    guard let context = CGContext(
        data: nil, width: image.width, height: image.height,
        bitsPerComponent: 8, bytesPerRow: 0,
        space: CGColorSpace(name: CGColorSpace.sRGB)!,
        bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
    else { fail("cannot draw \(path)") }
    let rect = CGRect(x: 0, y: 0, width: image.width, height: image.height)
    context.setFillColor(background)
    context.fill(rect)
    context.draw(image, in: rect)
    guard let flat = context.makeImage(),
          let destination = CGImageDestinationCreateWithURL(
              url as CFURL, UTType.png.identifier as CFString, 1, nil)
    else { fail("cannot write \(path)") }
    CGImageDestinationAddImage(destination, flat, nil)
    guard CGImageDestinationFinalize(destination) else { fail("cannot write \(path)") }
}
