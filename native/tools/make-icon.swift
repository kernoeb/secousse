// Draws the Secousse app icon, in the style of Gitublo's and Turlupin's.
//
//   swift tools/make-icon.swift assets
//
// Writes icon-macos.png (the tile inset on a transparent canvas, as macOS
// draws icons) and icon.png (the tile filling the canvas, for Linux and
// Windows), and logo.png (the mark alone, for the top bar). Everything is laid out on a 1024 grid, so it stays sharp at 16 px.
// The mark is a chat bubble with a play mark, shaking: a jolt, a "secousse".

import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

let grid: CGFloat = 1024
let centre = grid / 2

let groundTop = CGColor(red: 0.086, green: 0.098, blue: 0.133, alpha: 1)  // #161922
let groundBottom = CGColor(red: 0.059, green: 0.067, blue: 0.082, alpha: 1)  // #0F1115
let markTop = CGColor(red: 0.780, green: 0.651, blue: 1.000, alpha: 1)  // #C7A6FF
let markBottom = CGColor(red: 0.569, green: 0.275, blue: 1.000, alpha: 1)  // #9146FF, Twitch purple

let args = CommandLine.arguments
let outputDir = args.count > 1 ? args[1] : "assets"
/// The mark's size on the tile: room around it, as Gitublo's ring has.
let markScale: CGFloat = 0.78

/// A play triangle with rounded corners, centred on `c`, pointing right.
func play(_ c: CGPoint, size s: CGFloat) -> CGPath {
    let p = CGMutablePath()
    let h = s * 0.58
    p.move(to: CGPoint(x: c.x - s * 0.38, y: c.y + h))
    p.addLine(to: CGPoint(x: c.x + s * 0.62, y: c.y))
    p.addLine(to: CGPoint(x: c.x - s * 0.38, y: c.y - h))
    p.closeSubpath()
    // A stroke of the same shape rounds the corners.
    let round = p.copy(strokingWithWidth: s * 0.22, lineCap: .round, lineJoin: .round, miterLimit: 10)
    let both = CGMutablePath()
    both.addPath(p)
    both.addPath(round)
    return both
}

func markA() -> (fill: [CGPath], holes: [CGPath]) {
    // The bubble: a rounded rectangle with a tail under it, as the old icon.
    let body = CGRect(x: centre - 250, y: centre - 150, width: 500, height: 380)
    let bubble = CGMutablePath()
    bubble.addPath(CGPath(roundedRect: body, cornerWidth: 90, cornerHeight: 90, transform: nil))
    bubble.move(to: CGPoint(x: centre - 70, y: body.minY + 2))
    bubble.addLine(to: CGPoint(x: centre, y: body.minY - 110))
    bubble.addLine(to: CGPoint(x: centre + 70, y: body.minY + 2))
    bubble.closeSubpath()
    let tri = play(CGPoint(x: centre + 10, y: body.midY), size: 150)
    // Motion lines on both sides: the bubble shakes.
    var lines: [CGPath] = []
    for (i, dy) in [-80.0, 0.0, 80.0].enumerated() {
        let len: CGFloat = i == 1 ? 90 : 62
        for side in [-1.0, 1.0] {
            let x0 = centre + CGFloat(side) * 300
            let l = CGMutablePath()
            l.move(to: CGPoint(x: x0, y: body.midY + CGFloat(dy)))
            l.addLine(to: CGPoint(x: x0 + CGFloat(side) * len, y: body.midY + CGFloat(dy)))
            lines.append(l.copy(strokingWithWidth: 40, lineCap: .round, lineJoin: .round, miterLimit: 10))
        }
    }
    return ([bubble] + lines, [tri])
}

func gradient(_ colors: [CGColor]) -> CGGradient {
    CGGradient(colorsSpace: CGColorSpaceCreateDeviceRGB(), colors: colors as CFArray, locations: nil)!
}

func paint(_ context: CGContext, _ path: CGPath) {
    context.saveGState()
    context.addPath(path)
    context.clip()
    context.drawLinearGradient(
        gradient([markTop, markBottom]),
        start: CGPoint(x: 0, y: centre + 300), end: CGPoint(x: 0, y: centre - 300), options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
    context.restoreGState()
}

func render(_ pixels: Int, inset: CGFloat, radius: CGFloat) -> CGImage {
    let context = CGContext(
        data: nil, width: pixels, height: pixels, bitsPerComponent: 8, bytesPerRow: 0,
        space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    context.interpolationQuality = .high
    context.scaleBy(x: CGFloat(pixels) / grid, y: CGFloat(pixels) / grid)
    let body = CGRect(x: inset, y: inset, width: grid - inset * 2, height: grid - inset * 2)
    let tile = CGPath(roundedRect: body, cornerWidth: radius, cornerHeight: radius, transform: nil)
    context.saveGState()
    context.addPath(tile)
    context.clip()
    context.drawLinearGradient(
        gradient([groundTop, groundBottom]),
        start: CGPoint(x: 0, y: body.maxY), end: CGPoint(x: 0, y: body.minY), options: [])
    // The purple haze behind the mark. It only shows on the large sizes.
    context.drawRadialGradient(
        gradient([CGColor(red: 0.569, green: 0.275, blue: 1, alpha: 0.20), CGColor(red: 0.569, green: 0.275, blue: 1, alpha: 0)]),
        startCenter: CGPoint(x: centre, y: centre), startRadius: 120,
        endCenter: CGPoint(x: centre, y: centre), endRadius: 520, options: [.drawsBeforeStartLocation])
    context.restoreGState()
    context.saveGState()
    context.addPath(tile)
    context.setStrokeColor(CGColor(red: 1, green: 1, blue: 1, alpha: 0.09))
    context.setLineWidth(3)
    context.strokePath()
    context.restoreGState()

    let mark = markA()
    context.translateBy(x: centre, y: centre)
    context.scaleBy(x: markScale, y: markScale)
    context.translateBy(x: -centre, y: -centre)
    for p in mark.fill { paint(context, p) }
    // The play mark is cut out in the ground colour.
    context.saveGState()
    for p in mark.holes { context.addPath(p) }
    context.setFillColor(groundBottom)
    context.fillPath()
    context.restoreGState()
    return context.makeImage()!
}

/// The mark alone on a transparent square, as wide as the square: the top bar
/// draws it on its own dark ground, where a tile would read as a box.
func renderLogo(_ pixels: Int) -> CGImage {
    let context = CGContext(
        data: nil, width: pixels, height: pixels, bitsPerComponent: 8, bytesPerRow: 0,
        space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    context.interpolationQuality = .high
    // The mark spans x ±390 around the centre of the grid. The bubble's body
    // (y -150…+230) is what the eye centres, not the thin tail under it.
    let span: CGFloat = 800
    context.scaleBy(x: CGFloat(pixels) / span, y: CGFloat(pixels) / span)
    context.translateBy(x: span / 2 - centre, y: span / 2 - (centre + 40))
    let mark = markA()
    for p in mark.fill { paint(context, p) }
    // Without a tile, the play mark is a real hole.
    context.saveGState()
    for p in mark.holes { context.addPath(p) }
    context.setBlendMode(.clear)
    context.fillPath()
    context.restoreGState()
    return context.makeImage()!
}

func write(_ image: CGImage, to url: URL) {
    guard let d = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil)
    else { fatalError("cannot write \(url.path)") }
    CGImageDestinationAddImage(d, image, nil)
    guard CGImageDestinationFinalize(d) else { fatalError("cannot finalize \(url.path)") }
}

let output = URL(filePath: outputDir)
try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
write(render(1024, inset: 100, radius: 185), to: output.appending(path: "icon-macos.png"))
write(render(1024, inset: 0, radius: 225), to: output.appending(path: "icon.png"))
write(renderLogo(128), to: output.appending(path: "logo.png"))
print("wrote \(output.path)")
