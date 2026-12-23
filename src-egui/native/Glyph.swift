// Draw a single fallback cluster through the system font cascade. Epaint
// caches the result in its regular atlas. No full emoji or CJK font copy.
import CoreGraphics
import CoreText
import Foundation

public typealias ClaudetteGlyphReceiver = @convention(c) (
    UnsafeMutableRawPointer, UnsafeRawPointer, Int, Int, Int, Int, Float, Bool
) -> Void

@_cdecl("claudette_system_glyph")
public func claudetteSystemGlyph(
    _ input: UnsafePointer<UInt8>, _ length: Int, _ pixels: Float, _ scale: Float,
    _ result: UnsafeMutableRawPointer, _ receive: ClaudetteGlyphReceiver
) {
    autoreleasepool {
        guard length > 0, length <= 128, pixels.isFinite, (1...256).contains(pixels),
              scale.isFinite, (0.5...8).contains(scale),
              let text = String(bytes: UnsafeBufferPointer(start: input, count: length), encoding: .utf8),
              let system = CTFontCreateUIFontForLanguage(.system, CGFloat(pixels / scale), nil)
        else { return }
        // Laid out in points: small emoji are drawn larger than their size.
        let scale = CGFloat(scale)
        let attributes: [NSAttributedString.Key: Any] = [
            NSAttributedString.Key(kCTFontAttributeName as String): system,
            NSAttributedString.Key(kCTForegroundColorAttributeName as String): CGColor(gray: 1, alpha: 1),
        ]
        let line = CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: attributes))
        var ascent: CGFloat = 0, descent: CGFloat = 0
        let advance = CTLineGetTypographicBounds(line, &ascent, &descent, nil) * scale
        ascent *= scale
        descent *= scale
        guard advance > 0, advance <= 1024, ascent + descent <= 512 else { return }
        var color = false
        for run in CTLineGetGlyphRuns(line) as! [CTRun] {
            let attrs = CTRunGetAttributes(run) as NSDictionary
            guard let face = attrs[kCTFontAttributeName] else { continue }
            let font = face as! CTFont
            if (CTFontCopyPostScriptName(font) as String).contains("LastResort") { return }
            if CTFontGetSymbolicTraits(font).contains(.traitColorGlyphs) { color = true }
        }
        let pad = max(1, Int(ceil(pixels * 0.12)))
        let baseline = Int(ceil(descent)) + pad
        let w = Int(ceil(advance)) + 2 * pad
        let h = Int(ceil(ascent)) + pad + baseline
        let flags = CGBitmapInfo.byteOrder32Big.rawValue | CGImageAlphaInfo.premultipliedLast.rawValue
        guard let space = CGColorSpace(name: CGColorSpace.sRGB),
              let canvas = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8,
                                     bytesPerRow: 4 * w, space: space, bitmapInfo: flags),
              let rgba = canvas.data else { return }
        canvas.setShouldSmoothFonts(false)
        canvas.scaleBy(x: scale, y: scale)
        canvas.textPosition = CGPoint(x: CGFloat(pad) / scale, y: CGFloat(baseline) / scale)
        CTLineDraw(line, canvas)
        withExtendedLifetime(canvas) {
            receive(result, rgba, w, h, -pad, baseline - h, Float(advance), color)
        }
    }
}
