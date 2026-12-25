import Foundation
import Testing
@testable import Loom

/// The loom.toml the app creates holds only comments under an empty `[guard]` table, so it changes nothing, and a
/// file already there is never written over.
@Suite struct LoomTomlTests {
    private let guards: JSON = ["min_disk_gb": 10, "min_free_memory_pct": 15, "max_swap_gb": 6, "max_load_1m": 6.5, "wait": "20m \"soon\""]

    @Test func theTemplateIsCommentsOnly() {
        let lines = LoomToml.template(guards).split(separator: "\n", omittingEmptySubsequences: true)
        let live = lines.filter { !$0.hasPrefix("#") }
        #expect(live == ["[guard]"], "only the table header is not a comment: \(live)")
        #expect(lines.contains("# min_disk_gb = 10"), "a whole number stays an integer, never a quoted string")
        #expect(lines.contains("# max_load_1m = 6.5"), "a fraction is written in full")
        #expect(lines.contains(#"# wait = "20m \"soon\"""#), "strings are TOML-escaped")
    }

    @Test func aFileAlreadyThereIsLeftAsItIs() throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: "loom-toml-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        let file = dir.appending(path: "loom.toml")
        try LoomToml.create(file, guards: guards)
        #expect(try String(contentsOf: file, encoding: .utf8) == LoomToml.template(guards))
        let mine = Data("[guard]\nmin_disk_gb = 3\n".utf8)
        try mine.write(to: file)
        try LoomToml.create(file, guards: guards)
        #expect(try Data(contentsOf: file) == mine)
    }
}
