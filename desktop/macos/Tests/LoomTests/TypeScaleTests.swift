import Foundation
import Testing

/// Every font the app sets text in comes from a scale (TextStyle and Glyph in Scale.swift, MarkdownStyle for
/// documents): a size typed into a view is one nobody tuned with the rest.
@Suite struct TypeScaleTests {
    @Test func noViewTypesItsOwnFontSize() throws {
        let sources = URL(filePath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "Sources/Loom")
        let typed = /\.font\(\.system\(size: *[0-9]|Font\.system\(size: *[0-9]|NSFont\.\w*[sS]ystemFont\(ofSize: *[0-9]/
        var found: [String] = []
        let files = try #require(FileManager.default.enumerator(at: sources, includingPropertiesForKeys: nil))
        for case let file as URL in files where file.pathExtension == "swift" && file.lastPathComponent != "Scale.swift" {
            let lines = try String(contentsOf: file, encoding: .utf8).split(separator: "\n", omittingEmptySubsequences: false)
            for (index, line) in lines.enumerated() where line.contains(typed) {
                found.append("\(file.lastPathComponent):\(index + 1)")
            }
        }
        #expect(found.isEmpty, "Sizes typed outside the scale: \(found)")
    }
}
