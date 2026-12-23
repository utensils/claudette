// Decode untrusted workspace images on demand on a worker thread. Only
// in-memory data crosses this boundary. ImageIO never receives a file URL.
import AppKit
import ImageIO

public typealias ClaudetteImageReceiver = @convention(c) (
    UnsafeMutableRawPointer, UnsafeRawPointer, Int, Int, Int, Int
) -> Void

// Limit SVG to a self-contained drawing. Local paint servers, masks and
// internal symbol references are common even in very small project icons.
private final class Drawing: NSObject, XMLParserDelegate {
    private var root = false
    private var depth = 0
    private var elements = 0
    private var allowed = true

    static func accepts(_ data: Data) -> Bool {
        guard data.count <= 4 * 1024 * 1024,
              let text = String(data: data, encoding: .utf8),
              !text.contains("<!ENTITY"), !text.contains("<!DOCTYPE"),
              !text.contains("<?xml-stylesheet") else { return false }
        let drawing = Drawing()
        let parser = XMLParser(data: data)
        parser.shouldResolveExternalEntities = false
        parser.delegate = drawing
        return parser.parse() && drawing.root && drawing.allowed
    }

    private func local(_ value: String) -> Bool {
        let v = value.lowercased().filter { !$0.isWhitespace }
        if v.contains("@import") || v.contains("\\") { return false }
        return v.components(separatedBy: "url(").dropFirst().allSatisfy {
            $0.hasPrefix("#") || $0.hasPrefix("\"#") || $0.hasPrefix("'#")
        }
    }

    func parser(_ parser: XMLParser, didStartElement element: String,
                namespaceURI: String?, qualifiedName: String?,
                attributes: [String: String] = [:]) {
        elements += 1
        depth += 1
        if depth == 1 { root = element == "svg" }
        if !root || elements > 50000 || depth > 128 ||
            ["script", "foreignobject", "image", "style", "feimage"].contains(element.lowercased()) {
            allowed = false
            parser.abortParsing()
            return
        }
        for (key, value) in attributes {
            let name = key.lowercased()
            if name.hasPrefix("on") || name == "xml:base" ||
                ((name == "href" || name.hasSuffix(":href")) && !value.hasPrefix("#")) ||
                (name != "d" && !local(value)) {
                allowed = false
                parser.abortParsing()
                return
            }
        }
    }

    func parser(_ parser: XMLParser, didEndElement element: String,
                namespaceURI: String?, qualifiedName: String?) {
        depth -= 1
    }
}

// Rasterize the first page in memory. There is no PDF viewer, script
// execution, file resolution or external URL opening in this path.
private func firstPage(_ data: Data, _ limit: Int) -> (CGImage, Int, Int)? {
    guard let provider = CGDataProvider(data: data as CFData),
          let pdf = CGPDFDocument(provider), !pdf.isEncrypted,
          let page = pdf.page(at: 1) else { return nil }
    let crop = page.getBoxRect(.cropBox)
    let rotated = page.rotationAngle % 180 != 0
    let width = rotated ? crop.height : crop.width
    let height = rotated ? crop.width : crop.height
    guard width.isFinite, height.isFinite, width >= 1, height >= 1,
          width <= 65536, height <= 65536,
          let space = CGColorSpace(name: CGColorSpace.sRGB) else { return nil }
    let scale = CGFloat(limit) / max(width, height)
    let w = max(1, Int((width * scale).rounded()))
    let h = max(1, Int((height * scale).rounded()))
    guard let canvas = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8,
                                 bytesPerRow: 4 * w, space: space,
                                 bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
    let bounds = CGRect(x: 0, y: 0, width: w, height: h)
    canvas.setFillColor(CGColor(gray: 1, alpha: 1))
    canvas.fill(bounds)
    // CGPDFPage centers a small page in a larger target without
    // enlarging it. Apply scale here and let the page transform handle
    // only its origin and rotation.
    canvas.scaleBy(x: scale, y: scale)
    let pageRect = CGRect(x: 0, y: 0, width: width, height: height)
    canvas.concatenate(page.getDrawingTransform(.cropBox, rect: pageRect, rotate: 0, preserveAspectRatio: true))
    canvas.drawPDFPage(page)
    guard let image = canvas.makeImage() else { return nil }
    return (image, w, h)
}

private func decodeFrame(_ data: Data, _ limit: Int, _ vector: Bool) -> (CGImage, Int, Int)? {
    if vector {
        // An NSImage constructed from SVG data doesn't need a web view.
        // Reject other formats which AppKit would also try to interpret.
        guard Drawing.accepts(data), let image = NSImage(data: data) else { return nil }
        let bounds = image.size
        guard bounds.width.isFinite, bounds.height.isFinite,
              bounds.width >= 1, bounds.height >= 1,
              bounds.width * bounds.height <= 16_777_216,
              bounds.width <= 16384, bounds.height <= 16384 else { return nil }
        let scale = min(2, CGFloat(limit) / max(bounds.width, bounds.height))
        var rect = CGRect(x: 0, y: 0, width: bounds.width * scale, height: bounds.height * scale)
        guard let frame = image.cgImage(forProposedRect: &rect, context: nil, hints: nil) else { return nil }
        return (frame, Int(bounds.width), Int(bounds.height))
    }
    guard let source = CGImageSourceCreateWithData(data as CFData, nil),
          let type = CGImageSourceGetType(source) as String?,
          type != "public.svg-image", type != "com.adobe.pdf",
          let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
          let width = props[kCGImagePropertyPixelWidth] as? Int,
          let height = props[kCGImagePropertyPixelHeight] as? Int,
          width > 0, height > 0, width <= 65536, height <= 65536,
          width * height <= 100_000_000 else { return nil }
    let options: [CFString: Any] = [
        kCGImageSourceCreateThumbnailFromImageAlways: true,
        kCGImageSourceCreateThumbnailWithTransform: true,
        kCGImageSourceThumbnailMaxPixelSize: limit,
    ]
    guard let frame = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { return nil }
    let rotated = (props[kCGImagePropertyOrientation] as? Int ?? 1) >= 5
    return rotated ? (frame, height, width) : (frame, width, height)
}

@_cdecl("claudette_egui_image_preview")
public func claudetteImagePreview(
    bytes: UnsafeRawPointer, count: Int, limit: Int, vector: UInt8,
    result: UnsafeMutableRawPointer, receive: ClaudetteImageReceiver
) {
    autoreleasepool {
        let data = Data(bytes: bytes, count: count)
        guard let (image, originalWidth, originalHeight) = (vector == 2 ? firstPage(data, limit) : decodeFrame(data, limit, vector == 1)),
              image.width > 0, image.height > 0,
              let colorSpace = CGColorSpace(name: CGColorSpace.sRGB) else { return }
        let scale = min(1, CGFloat(limit) / CGFloat(max(image.width, image.height)))
        let w = max(1, Int((CGFloat(image.width) * scale).rounded()))
        let h = max(1, Int((CGFloat(image.height) * scale).rounded()))
        let flags = CGBitmapInfo.byteOrder32Big.rawValue | CGImageAlphaInfo.premultipliedLast.rawValue
        guard let canvas = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8,
                                     bytesPerRow: 4 * w, space: colorSpace, bitmapInfo: flags),
              let pixels = canvas.data else { return }
        canvas.interpolationQuality = .high
        canvas.draw(image, in: CGRect(x: 0, y: 0, width: w, height: h))
        receive(result, pixels, w, h, originalWidth, originalHeight)
    }
}

// Only called after the user chooses Copy from an attachment menu.
@_cdecl("claudette_copy_attachment")
public func copyAttachment(_ bytes: UnsafeRawPointer, _ count: Int, _ image: Bool) -> Bool {
    autoreleasepool {
        let data = Data(bytes: bytes, count: count)
        let value: NSPasteboardWriting
        if image {
            guard let source = CGImageSourceCreateWithData(data as CFData, nil),
                  let info = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
                  let w = info[kCGImagePropertyPixelWidth] as? Int,
                  let h = info[kCGImagePropertyPixelHeight] as? Int,
                  w > 0, h > 0, w <= 65536, h <= 65536, w * h <= 32000000,
                  let cg = CGImageSourceCreateImageAtIndex(source, 0, nil) else { return false }
            value = NSImage(cgImage: cg, size: NSSize(width: w, height: h))
        } else {
            guard let path = String(data: data, encoding: .utf8) else { return false }
            value = NSURL(fileURLWithPath: path)
        }
        let board = NSPasteboard.general
        board.clearContents()
        return board.writeObjects([value])
    }
}


public typealias ClaudetteFileReceiver = @convention(c) (
    UnsafeMutableRawPointer, UnsafeRawPointer, Int, UInt8
) -> Void

private let chatFileTypes: [NSPasteboard.PasteboardType] = [
    .fileURL, .png, .init("public.jpeg"), .init("com.compuserve.gif"), .init("org.webmproject.webp"), .pdf, .tiff,
]

// A Paste in a focused composer is the only caller. Checking the revision
// again on the worker prevents a later clipboard change being attached.
@_cdecl("claudette_chat_paste_revision")
public func chatPasteRevision() -> Int {
    let board = NSPasteboard.general
    let revision = board.changeCount
    return board.availableType(from: chatFileTypes) == nil ? -1 : revision
}

private func sendData(_ data: Data, _ kind: UInt8, _ result: UnsafeMutableRawPointer,
                      _ receive: ClaudetteFileReceiver) {
    data.withUnsafeBytes { bytes in
        if let base = bytes.baseAddress, !bytes.isEmpty {
            receive(result, base, bytes.count, kind)
        }
    }
}

private func compressedPhoto(_ data: Data) -> Data? {
    // Photo attachments: long edge <= 2000, JPEG quality 0.82.
    guard let (frame, _, _) = decodeFrame(data, 2000, false) else { return nil }
    return NSBitmapImageRep(cgImage: frame).representation(using: .jpeg, properties: [.compressionFactor: 0.82])
}

@_cdecl("claudette_chat_compress_photo")
public func chatCompressPhoto(_ bytes: UnsafeRawPointer, _ count: Int,
                              _ result: UnsafeMutableRawPointer, _ receive: ClaudetteFileReceiver) {
    autoreleasepool {
        if let jpeg = compressedPhoto(Data(bytes: bytes, count: count)), jpeg.count < count {
            sendData(jpeg, 2, result, receive)
        }
    }
}

@_cdecl("claudette_chat_read_paste")
public func chatReadPaste(_ revision: Int, _ result: UnsafeMutableRawPointer,
                          _ receive: ClaudetteFileReceiver) {
    autoreleasepool {
        let board = NSPasteboard.general
        guard board.changeCount == revision,
              let type = board.availableType(from: chatFileTypes),
              let index = chatFileTypes.firstIndex(of: type) else { return }
        if type == .fileURL {
            guard let value = board.string(forType: type), let url = URL(string: value),
                  url.isFileURL, url.host == nil || url.host == "" || url.host == "localhost",
                  board.changeCount == revision else { return }
            sendData(Data(url.path.utf8), 0, result, receive)
            return
        }
        guard let data = board.data(forType: type), board.changeCount == revision else { return }
        if type == .tiff {
            guard data.count <= 128 * 1024 * 1024, let (frame, _, _) = decodeFrame(data, 8192, false),
                  let png = NSBitmapImageRep(cgImage: frame).representation(using: .png, properties: [:]) else { return }
            if png.count > 3_932_160, let jpeg = compressedPhoto(png) {
                sendData(jpeg, 2, result, receive)
            } else {
                sendData(png, 1, result, receive)
            }
        } else if data.count <= 20 * 1024 * 1024 {
            sendData(data, UInt8(index), result, receive)
        }
    }
}
