import Foundation
import Testing

/// Every font the app sets text in comes from a scale: TextStyle and Glyph in Scale.swift, and MarkdownStyle for the
/// document reader. A size worked out in a view, typed or computed, is one nobody tuned with the rest.
@Suite struct TypeScaleTests {
    static let sources = URL(filePath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .appending(path: "Sources/Loom")

    @Test func noViewTypesItsOwnFontSize() throws {
        let sources = Self.sources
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

    /// The text scale sits on the system's text styles, not on fixed sizes: the hook macOS gives for following its
    /// text size. (SwiftUI on the Mac ignores `dynamicTypeSize`, so the larger sizes cannot be drawn in a test.)
    @Test func textSitsOnTextStyles() throws {
        let scale = Self.sources.appending(path: "Design/Scale.swift")
        let text = try String(contentsOf: scale, encoding: .utf8)
        let body = try #require(text.components(separatedBy: "enum TextStyle {").last?.components(separatedBy: "\n}\n").first)
        let fonts = body.components(separatedBy: "\n").filter { $0.contains("Font.system(") }
        #expect(fonts.count >= 15)
        #expect(fonts.allSatisfy { !$0.contains("size:") }, "TextStyle sets a fixed size: \(fonts.filter { $0.contains("size:") })")
    }

    /// Spacing and padding typed in a view sit on a 2 pt grid (1 pt is left for hairline nudges), so the same gap
    /// reads the same on every page.
    @Test func spacingSitsOnATwoPointGrid() throws {
        var found: [String] = []
        let files = try #require(FileManager.default.enumerator(at: Self.sources, includingPropertiesForKeys: nil))
        for case let file as URL in files where file.pathExtension == "swift" {
            let lines = try String(contentsOf: file, encoding: .utf8).split(separator: "\n", omittingEmptySubsequences: false)
            for (index, line) in lines.enumerated() {
                for match in line.matches(of: /(?:spacing: |padding\((?:\.[a-zA-Z]+, )?)(\d+)(?=[,)])/) {
                    if let value = Int(match.output.1), value > 1, value % 2 == 1 { found.append("\(file.lastPathComponent):\(index + 1)") }
                }
            }
        }
        #expect(found.isEmpty, "Odd spacing: \(found)")
    }
}
