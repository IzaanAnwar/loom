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

    /// The index just past the bracket that closes the one at `open`.
    static func closing(_ text: [Character], from open: Int, _ opener: Character = "{", _ closer: Character = "}") -> Int {
        var depth = 0
        for index in open..<text.count {
            if text[index] == opener { depth += 1 }
            if text[index] == closer {
                depth -= 1
                if depth == 0 { return index + 1 }
            }
        }
        return text.count
    }

    /// The first index at or after `index` that isn't a space or tab.
    static func skipSpaces(_ text: [Character], _ index: Int) -> Int {
        var index = index
        while index < text.count, text[index] == " " || text[index] == "\t" { index += 1 }
        return index
    }

    /// Every Button, Menu, Link and Toggle whose label is only an image or a mark, with where it starts: VoiceOver
    /// reads such a control by its symbol's file name unless it has an accessibility label, on the control or inside
    /// its label.
    static func iconOnlyButtons(in source: String) -> [(line: Int, labelled: Bool)] {
        let text = Array(source)
        var found: [(Int, Bool)] = []
        for match in source.matches(of: /\b(Button|Menu|Link|Toggle)\b/) {
            let kind = String(match.output.1)
            let start = source.distance(from: source.startIndex, to: match.range.lowerBound)
            var index = skipSpaces(text, start + kind.count)
            var arguments = ""
            if index < text.count, text[index] == "(" {
                let end = closing(text, from: index, "(", ")")
                arguments = String(text[index..<end])
                index = skipSpaces(text, end)
            }
            guard index < text.count, text[index] == "{" else { continue }
            var end = closing(text, from: index)
            var label = String(text[index..<end])
            if kind == "Menu" || (kind == "Button" && !arguments.contains("action:")) {
                // The first closure is the action or the menu's items; the label is the one after `label:`.
                let rest = String(text[end..<min(end + 40, text.count)])
                guard let next = rest.firstMatch(of: /^\s*label:\s*\{/) else { continue }
                let labelOpen = end + rest.distance(from: rest.startIndex, to: next.range.upperBound) - 1
                end = closing(text, from: labelOpen)
                label = String(text[labelOpen..<end])
            } else if arguments.firstMatch(of: /^\(\s*"/) != nil {
                continue
            }
            guard label.firstMatch(of: /Image\(|Avatar\(|Mark\(/) != nil, label.firstMatch(of: /Text\(|Label\(/) == nil else { continue }
            // Its modifiers: the rest of the closing line, then each line that starts with a dot, up to the next view.
            let lines = String(text[end...]).components(separatedBy: "\n")
            let modifiers = [lines[0]] + lines.dropFirst().prefix { line in
                let trimmed = line.trimmingCharacters(in: .whitespaces)
                return trimmed.hasPrefix(".") || trimmed.hasPrefix("//")
            }
            let labelled = (modifiers + [label]).contains { $0.contains(".accessibilityLabel(") }
            found.append((text[..<start].filter { $0 == "\n" }.count + 1, labelled))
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
        // A call in the arguments, a menu, a link and a toggle with only a mark for a label.
        #expect(Self.iconOnlyButtons(in: "Button(action: { close(now: true) }) { Image(systemName: \"xmark\") }").map(\.labelled) == [false])
        #expect(Self.iconOnlyButtons(in: "Menu { items } label: { Image(systemName: \"ellipsis\") }").map(\.labelled) == [false])
        #expect(Self.iconOnlyButtons(in: "Link(destination: url) { Image(systemName: \"link\") }").map(\.labelled) == [false])
        #expect(Self.iconOnlyButtons(in: "Toggle(isOn: $on) { AgentMark(name: name) }").map(\.labelled) == [false])
        // A label on the next view down doesn't count for this one.
        let sibling = bare + "\nText(\"Close\")\n    .accessibilityLabel(\"Close\")"
        #expect(Self.iconOnlyButtons(in: sibling).map(\.labelled) == [false])
    }

    /// Words in `Ink.tertiary` read under 4.5:1 on a picked row, and `Ink.accent` under 4.5:1 on a light card; words
    /// take `Ink.quiet`, which steps up on a lifted row, and `Ink.link`. The two stay for marks, fills and strokes.
    /// The document reader's attributed text is the one exception: it sits on the page alone, never on a row.
    static func plainInkWords(in source: String, file: String) -> [Int] {
        let words = /foregroundStyle\([^\n]*Ink\.(tertiary|accent)\b|foregroundColor: NSColor\(Ink\.(tertiary|accent)\)/
        return source.components(separatedBy: "\n").enumerated().compactMap { index, line in
            guard line.firstMatch(of: words) != nil else { return nil }
            if file == "MarkdownReader.swift", !line.contains("Ink.accent") { return nil }
            return index + 1
        }
    }

    @Test func wordsTakeQuietInkNotTertiary() throws {
        var found: [String] = []
        for (name, text) in try Self.files() where name != "Ink.swift" {
            found += Self.plainInkWords(in: text, file: name).map { "\(name):\($0)" }
        }
        #expect(found.isEmpty, "Words in Ink.tertiary or Ink.accent: \(found)")
        #expect(Self.plainInkWords(in: "Text(x).foregroundStyle(a ? Ink.bad : Ink.tertiary)", file: "X.swift") == [1])
        #expect(Self.plainInkWords(in: "Circle().fill(Ink.tertiary)", file: "X.swift").isEmpty)
    }

    /// A selection or hover wash drawn by hand, outside the press styles, sets `rowLifted` on what it lies under, so
    /// quiet words there step up as they do on a row. The send button's grey disc carries only its off arrow.
    static func unliftedWashes(in source: String) -> [Int] {
        let lines = source.components(separatedBy: "\n")
        return lines.indices.compactMap { index in
            guard lines[index].firstMatch(of: /fill\([^\n]*Ink\.(selected|hover)\b/) != nil else { return nil }
            let near = lines[max(0, index - 12)...min(lines.count - 1, index + 2)].joined(separator: "\n")
            return near.contains("\\.rowLifted") ? nil : index + 1
        }
    }

    @Test func handDrawnWashesLiftTheirWords() throws {
        let exempt: Set = ["Pressables.swift", "SendButton.swift", "Ink.swift"]
        var found: [String] = []
        var seen = 0
        for (name, text) in try Self.files() where !exempt.contains(name) {
            seen += text.matches(of: /fill\([^\n]*Ink\.(selected|hover)\b/).count
            found += Self.unliftedWashes(in: text).map { "\(name):\($0)" }
        }
        #expect(seen > 0, "the check found no hand-drawn wash, so it no longer reads the sources")
        #expect(found.isEmpty, "Washes whose words don't step up (set .environment(\\.rowLifted, …)): \(found)")
        #expect(Self.unliftedWashes(in: "content\n    .background(shape.fill(isOpen ? Ink.selected : .clear))") == [2])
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
    /// only. Springs and offsets go through `withMotion` and `Motion`, which read the setting themselves.
    @Test func slidesAndScalesHonourReduceMotion() throws {
        var found: [String] = []
        for (name, text) in try Self.files() {
            let lines = text.components(separatedBy: "\n")
            for (index, line) in lines.enumerated() where line.firstMatch(of: /\.move\(edge:|\.scale\(scale:|\.slide\b|\.push\(from:/) != nil {
                // Code, not comments: a line that only talks about Reduce Motion doesn't honour it.
                let near = lines[max(0, index - 3)...min(lines.count - 1, index + 1)]
                    .map { $0.components(separatedBy: "//")[0] }.joined()
                if near.firstMatch(of: /\.reducible\(|withMotion\(|Motion\.reduced|reduceMotion|accessibilityReduceMotion/) == nil {
                    found.append("\(name):\(index + 1)")
                }
            }
        }
        #expect(found.isEmpty, "Moves that ignore Reduce Motion: \(found)")
    }
}
