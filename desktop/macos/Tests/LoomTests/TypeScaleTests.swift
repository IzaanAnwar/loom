import Foundation
import Testing

/// Every font the app sets text in comes from a scale: TextStyle and Glyph in Scale.swift, and MarkdownStyle for the
/// document reader. A size worked out in a view, typed or computed, is one nobody tuned with the rest.
@Suite struct TypeScaleTests {
    @Test func noViewTypesItsOwnFontSize() throws {
        let sources = URL(filePath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "Sources/Loom")
        let sized = /\.system\(size:|[sS]ystemFont\(ofSize:/
        let scales: Set = ["Scale.swift", "MarkdownStyle.swift"]
        var found: [String] = []
        let files = try #require(FileManager.default.enumerator(at: sources, includingPropertiesForKeys: nil))
        for case let file as URL in files where file.pathExtension == "swift" && !scales.contains(file.lastPathComponent) {
            let lines = try String(contentsOf: file, encoding: .utf8).split(separator: "\n", omittingEmptySubsequences: false)
            for (index, line) in lines.enumerated() where line.contains(sized) {
                found.append("\(file.lastPathComponent):\(index + 1)")
            }
        }
        #expect(found.isEmpty, "Sizes typed outside the scale: \(found)")
    }
}
