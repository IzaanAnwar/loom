import Foundation
import SwiftUI
import Testing
@testable import Loom

/// Every key a hint on screen names ("Search (⌘K)", "Close (Esc)", "↩ Open") is bound to what it says.
@MainActor @Suite
struct ShortcutHintTests {
    private static let sources = URL(filePath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().appending(path: "Sources/Loom")

    /// One hint: the file it is in and the keys it names.
    struct Hint: CustomStringConvertible {
        let file: String
        let keys: String
        var description: String { "\(keys) in \(file)" }
    }

    private static func files() throws -> [(name: String, text: String)] {
        let walker = FileManager.default.enumerator(at: sources, includingPropertiesForKeys: nil)
        var out: [(String, String)] = []
        while let url = walker?.nextObject() as? URL {
            guard url.pathExtension == "swift" else { continue }
            out.append((url.lastPathComponent, try String(contentsOf: url, encoding: .utf8)))
        }
        return out
    }

    /// The hints the app's words carry: a key in brackets at the end of a string, and the palette's key row.
    static func hints() throws -> [Hint] {
        let bracketed = /\(((?:[⌃⌥⇧⌘]+[^)"\\ ]+)|Esc|↩)(?: and [⌃⌥⇧⌘]+[^)"\\ ]+)?\)/
        let paletteKeys = /\("(↑↓|↩|⌘↩|⇥|esc)", "[A-Z][a-z]+"\)/
        var out: [Hint] = []
        for (name, text) in try files() {
            for line in text.split(separator: "\n") where !line.trimmingCharacters(in: .whitespaces).hasPrefix("//") {
                for match in line.matches(of: bracketed) { out.append(Hint(file: name, keys: String(match.output.1))) }
                for match in line.matches(of: paletteKeys) { out.append(Hint(file: name, keys: String(match.output.1))) }
            }
        }
        return out
    }

    /// The shortcuts bound anywhere: the menus' actions, and each `.keyboardShortcut` in the sources.
    static func bound() throws -> Set<String> {
        var keys = Set(TodayModel().actions.map(\.shortcutText))
        // Settings has ⌘, from its own scene.
        keys.insert("⌘,")
        let shortcut = /\.keyboardShortcut\((?:"(.)"|\.(\w+))(?:, modifiers: \[?([.\w, ]+)\]?)?\)/
        for (_, text) in try files() {
            for match in text.matches(of: shortcut) {
                let key: String = if let letter = match.output.1 { String(letter).uppercased() } else {
                    switch match.output.2.map(String.init) {
                    case "return": "↩"
                    case "upArrow": "↑"
                    case "downArrow": "↓"
                    default: ""
                    }
                }
                let modifiers = match.output.3.map(String.init) ?? ".command"
                var text = ""
                if modifiers.contains("control") { text += "⌃" }
                if modifiers.contains("option") { text += "⌥" }
                if modifiers.contains("shift") { text += "⇧" }
                if modifiers.contains("command") || match.output.1 != nil && match.output.3 == nil { text += "⌘" }
                if !key.isEmpty { keys.insert(text + key) }
            }
        }
        return keys
    }

    /// Whether a file binds what a hint of `keys` says: Esc closes something there, Return sends or opens there.
    private static func binds(_ keys: String, in text: String) -> Bool {
        switch keys {
        case "Esc", "esc":
            ["closesOnEscape(", "closesSheetOnEscape(", ".onExitCommand", "onKeyPress(.escape", ".cancelAction"].contains(where: text.contains)
        case "↩":
            [".onSubmit", ".defaultAction", "onKeyPress(.return", "onKeyPress(keys: [.return]", "keyList(", "open: "].contains(where: text.contains)
        case "↑↓":
            ["onKeyPress(.downArrow", "keyList("].contains(where: text.contains)
        case "⇥":
            text.contains("onKeyPress(keys: [.tab")
        // A field that reads ⌘ off its own Return press.
        case "⌘↩":
            text.contains("onKeyPress(keys: [.return]") && text.contains("modifiers.contains(.command)")
        default: false
        }
    }

    @Test func theScanFindsTheHintsItShould() throws {
        let hints = try Self.hints().map(\.description)
        #expect(hints.contains("⌘K in WorkspaceView.swift"))
        #expect(hints.contains("Esc in ItemDetail.swift"))
        #expect(hints.contains("esc in Palette.swift"))
        #expect(hints.contains("⌘↩ in Palette.swift"))
        #expect(hints.contains("⌃⌘S in WorkspaceView.swift"))
    }

    @Test func everyHintNamesABoundKey() throws {
        let bound = try Self.bound()
        let files = Dictionary(try Self.files().map { ($0.name, $0.text) }) { first, _ in first }
        for hint in try Self.hints() {
            if hint.keys.contains(where: { "⌃⌥⇧⌘".contains($0) }) {
                let ok = bound.contains(hint.keys) || Self.binds(hint.keys, in: files[hint.file] ?? "")
                #expect(ok, "\(hint) names a shortcut nothing binds")
            } else {
                #expect(Self.binds(hint.keys, in: files[hint.file] ?? ""), "\(hint) names a key that file never handles")
            }
        }
    }

    /// ⌘1 to ⌘7, which search shows beside each place, open those places.
    @Test func placeShortcutsOpenTheirPlaces() {
        let model = TodayModel()
        for (index, place) in Destination.places.enumerated() {
            let action = model.actions.first { $0.id == "page.\(place.rawValue)" }
            #expect(action?.shortcutText == "⌘\(index + 1)")
            action?.run()
            #expect(model.page == place)
        }
    }

    /// The hinted window shortcuts do what their hints say.
    @Test func hintedShortcutsDoWhatTheySay() {
        let model = TodayModel()
        func run(_ shortcut: String) { model.actions.first { $0.shortcutText == shortcut && $0.isEnabled }?.run() }
        run("⌘K")
        #expect(model.search)
        let shown = model.shell.sidebarShown
        run("⌃⌘S")
        #expect(model.shell.sidebarShown != shown)
        // The choice is saved: put it back for the tests after this one.
        model.shell.sidebarShown = shown
        model.page = .work
        let layout = model.shell.layout
        run("⇧⌘L")
        #expect(model.shell.layout != layout)
    }
}

/// Actions that open a sheet are off while one is up, so a shortcut never queues a second sheet behind it.
@MainActor @Suite
struct SheetActionTests {
    @Test func sheetActionsWaitWhileASheetIsUp() {
        let model = TodayModel(client: StandInLoom(issues: []))
        func enabled() -> [Bool] { model.actions.filter { ["health.clean", "health.idle"].contains($0.id) }.map(\.isEnabled) }
        #expect(enabled() == [true, true])
        model.healthSheet = .clean
        #expect(enabled() == [false, false])
        model.healthSheet = nil
        model.create = true
        #expect(enabled() == [false, false])
        model.create = false
        model.previewedHit = SearchHit(["id": "msg:M-1", "kind": "message", "group": "messages", "title": "A hit",
                                        "target": "/room?m=M-1", "at": "2026-12-23T10:00:00.000Z"])
        #expect(model.previewedHit != nil)
        #expect(enabled() == [false, false])
    }
}
