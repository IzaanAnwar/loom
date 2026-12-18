import Foundation
import Testing

/// Every font the app sets text in comes from a scale: TextStyle and Glyph in Scale.swift, and MarkdownStyle in the
/// document reader's own files. A size worked out in a view, typed or computed, is one nobody tuned with the rest.
@Suite struct TypeScaleTests {
    @Test func noViewTypesItsOwnFontSize() throws {
        let sources = URL(filePath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "Sources/Loom")
        let sized = /\.system\(size:|[sS]ystemFont\(ofSize:/
        var found: [String] = []
        let files = try #require(FileManager.default.enumerator(at: sources, includingPropertiesForKeys: nil))
        let scales = { (name: String) in name == "Scale.swift" || name.hasPrefix("Markdown") }
        for case let file as URL in files where file.pathExtension == "swift" && !scales(file.lastPathComponent) {
            let lines = try String(contentsOf: file, encoding: .utf8).split(separator: "\n", omittingEmptySubsequences: false)
            for (index, line) in lines.enumerated() where line.contains(sized) {
                found.append("\(file.lastPathComponent):\(index + 1)")
            }
        }
        #expect(found.isEmpty, "Sizes typed outside the scale: \(found)")
    }
}
