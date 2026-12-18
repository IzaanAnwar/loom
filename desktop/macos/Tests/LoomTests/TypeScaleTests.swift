import Foundation
import Testing

/// Every font the app sets text in comes from a scale: TextStyle and Glyph in Scale.swift, and MarkdownStyle for the
/// document reader. A size worked out in a view, typed or computed, is one nobody tuned with the rest.
@Suite struct TypeScaleTests {
    /// The one computed size still in the reader, until MarkdownStyle names it.
    private static let pending = "ofSize: font.pointSize - 1"

    @Test func noViewTypesItsOwnFontSize() throws {
        // A size set anywhere but the scale, and one handed over by name, as the reader's files take MarkdownStyle's:
        // no number and no sum in it.
        let sized = /\.system\(size:|[sS]ystemFont\(ofSize:/
        let named = /(size|ofSize): *[A-Za-z_][A-Za-z0-9_.]*[,)]/
        let sources = URL(filePath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "Sources/Loom")
        var found: [String] = []
        let files = try #require(FileManager.default.enumerator(at: sources, includingPropertiesForKeys: nil))
        for case let file as URL in files where file.pathExtension == "swift" && file.lastPathComponent != "Scale.swift" {
            let reader = file.deletingLastPathComponent().lastPathComponent == "Pages" && file.lastPathComponent.hasPrefix("Markdown")
            let lines = try String(contentsOf: file, encoding: .utf8).split(separator: "\n", omittingEmptySubsequences: false)
            for (index, line) in lines.enumerated() where line.contains(sized) {
                if reader && (line.contains(named) || line.contains(Self.pending)) { continue }
                found.append("\(file.lastPathComponent):\(index + 1)")
            }
        }
        #expect(found.isEmpty, "Sizes typed outside the scale: \(found)")
    }
}
