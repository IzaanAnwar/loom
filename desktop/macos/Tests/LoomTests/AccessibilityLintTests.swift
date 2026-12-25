import Foundation
import Testing

/// Source checks that keep VoiceOver, Reduce Motion and Reduce Transparency from regressing.
@Suite struct AccessibilityLintTests {
    static let sources = URL(filePath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .appending(path: "Sources/Loom")

    static func files() throws -> [(name: String, text: String)] {
        let all = try #require(FileManager.default.enumerator(at: sources, includingPropertiesForKeys: nil))
        return try all.compactMap { $0 as? URL }.filter { $0.pathExtension == "swift" }
            .map { ($0.lastPathComponent, try String(contentsOf: $0, encoding: .utf8)) }
    }

    /// The index just past the brace that closes the one at `open`.
    static func closing(_ text: [Character], from open: Int) -> Int {
        var depth = 0
        for index in open..<text.count {
            if text[index] == "{" { depth += 1 }
            if text[index] == "}" {
                depth -= 1
                if depth == 0 { return index + 1 }
            }
        }
        return text.count
    }

    /// Every Button whose label is only an image, with where it starts: VoiceOver reads such a button by its symbol's
    /// file name unless it has an accessibility label.
    static func iconOnlyButtons(in source: String) -> [(line: Int, labelled: Bool)] {
        let text = Array(source)
        var found: [(Int, Bool)] = []
        for match in source.matches(of: /\bButton\s*(\([^)]*\))?\s*\{/) {
            let start = source.distance(from: source.startIndex, to: match.range.lowerBound)
            let open = source.distance(from: source.startIndex, to: match.range.upperBound) - 1
            var end = closing(text, from: open)
            var label = String(text[open..<end])
            let arguments = match.output.1.map(String.init) ?? ""
            // `Button { action } label: { label }`: the label is the second closure.
            if !arguments.contains("action:") {
                let rest = String(text[end..<min(end + 40, text.count)])
                guard let next = rest.firstMatch(of: /^\s*label:\s*\{/) else { continue }
                let labelOpen = end + rest.distance(from: rest.startIndex, to: next.range.upperBound) - 1
                end = closing(text, from: labelOpen)
                label = String(text[labelOpen..<end])
            }
            guard label.contains("Image("), label.firstMatch(of: /Text\(|Label\(/) == nil else { continue }
            let modifiers = String(text[end..<min(end + 600, text.count)]).components(separatedBy: "\n\n")[0]
            found.append((text[..<start].filter { $0 == "\n" }.count + 1, modifiers.contains(".accessibilityLabel(")))
        }
        return found
    }

    @Test func everyIconOnlyButtonHasALabel() throws {
        var missing: [String] = []
        var seen = 0
        for (name, text) in try Self.files() {
            for button in Self.iconOnlyButtons(in: text) {
                seen += 1
                if !button.labelled { missing.append("\(name):\(button.line)") }
            }
        }
        #expect(seen > 0, "the check found no icon-only button at all, so it no longer reads the sources")
        #expect(missing.isEmpty, "Icon-only buttons without .accessibilityLabel: \(missing)")
    }

    @Test func theCheckCatchesAnUnlabelledIconButton() {
        let bare = """
        Button { close() } label: {
            Image(systemName: "xmark")
        }
        .buttonStyle(.icon)
        """
        let labelled = bare + "\n.accessibilityLabel(\"Close\")"
        let worded = "Button(action: close) { Label(\"Close\", systemImage: \"xmark\") }"
        #expect(Self.iconOnlyButtons(in: bare).map(\.labelled) == [false])
        #expect(Self.iconOnlyButtons(in: labelled).map(\.labelled) == [true])
        #expect(Self.iconOnlyButtons(in: worded).isEmpty)
    }

    /// Materials and blur go see-through behind the window; under Reduce Transparency they must give way to a solid
    /// fill, so none is drawn without reading that setting in the same file.
    @Test func noMaterialWithoutReduceTransparency() throws {
        var found: [String] = []
        for (name, text) in try Self.files() where text.firstMatch(of: /Material\b|\.blur\(|NSVisualEffectView|glassEffect/) != nil {
            if !text.contains("accessibilityReduceTransparency") { found.append(name) }
        }
        #expect(found.isEmpty, "Materials drawn with no Reduce Transparency fallback: \(found)")
    }

    /// Slides and scales go through `.reducible`, `withMotion` or a Reduce Motion check, so Reduce Motion leaves fades
    /// only.
    @Test func slidesAndScalesHonourReduceMotion() throws {
        var found: [String] = []
        for (name, text) in try Self.files() {
            let lines = text.components(separatedBy: "\n")
            for (index, line) in lines.enumerated() where line.firstMatch(of: /\.move\(edge:|\.scale\(scale:|\.slide\b|\.push\(from:/) != nil {
                let near = lines[max(0, index - 3)...min(lines.count - 1, index + 1)].joined()
                if near.firstMatch(of: /reduce|Reduce|reduced|reducible/) == nil { found.append("\(name):\(index + 1)") }
            }
        }
        #expect(found.isEmpty, "Moves that ignore Reduce Motion: \(found)")
    }
}
