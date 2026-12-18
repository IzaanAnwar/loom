import Foundation
import Testing
@testable import Loom

/// Every link a message, an ask, a description or a document holds goes through `LinkPolicy.route`: only the web,
/// mail and loom leave the app, and a file opens only from a folder Docs reads, never as a program.
@Suite struct LinkPolicyTests {
    /// A folder Docs reads, with a document, a file Docs can't show, a script with and without its suffix, and a link
    /// that leads out of the folder.
    final class Folder {
        let root: URL
        let outside: URL

        init() throws {
            let base = FileManager.default.temporaryDirectory.appending(path: "link-policy-\(UUID().uuidString)").resolvingSymlinksInPath()
            root = base.appending(path: "docs")
            outside = base.appending(path: "elsewhere")
            let files = FileManager.default
            try files.createDirectory(at: root, withIntermediateDirectories: true)
            try files.createDirectory(at: outside, withIntermediateDirectories: true)
            try "# Plan".write(to: root.appending(path: "plan.md"), atomically: true, encoding: .utf8)
            try Data([0, 1, 2]).write(to: root.appending(path: "trace.bin"))
            for name in ["fix.command", "run"] {
                let script = root.appending(path: name)
                try "#!/bin/sh\necho hi".write(to: script, atomically: true, encoding: .utf8)
                try files.setAttributes([.posixPermissions: 0o755], ofItemAtPath: script.path)
            }
            try "secret".write(to: outside.appending(path: "notes.md"), atomically: true, encoding: .utf8)
            try files.createSymbolicLink(at: root.appending(path: "away.md"), withDestinationURL: outside.appending(path: "notes.md"))
        }

        deinit { try? FileManager.default.removeItem(at: root.deletingLastPathComponent()) }

        func route(_ link: String) -> LinkPolicy.Route {
            LinkPolicy.route(URL(string: link)!, roots: [root.path])
        }
    }

    @Test func webMailAndLoomLeaveTheApp() throws {
        let folder = try Folder()
        #expect(folder.route("https://github.com/certping-labs/loom/pull/6") == .system)
        #expect(folder.route("http://localhost:3000/board") == .system)
        #expect(folder.route("mailto:owner@example.org") == .system)
        #expect(folder.route("loom://work/CER-850") == .loom)
    }

    @Test(arguments: ["smb://server/share", "javascript:alert(1)", "ssh://host", "vnc://host", "x-apple.systempreferences:", "run.command", "notes.md"])
    func everyOtherSchemeIsRefused(_ link: String) throws {
        guard case .refused = try Folder().route(link) else { Issue.record("\(link) was not refused"); return }
    }

    @Test func aDocumentInADocsFolderOpensInDocs() throws {
        let folder = try Folder()
        #expect(folder.route(folder.root.appending(path: "plan.md").absoluteString) == .document(folder.root.appending(path: "plan.md").path))
    }

    @Test func anotherFileInADocsFolderIsShownInFinder() throws {
        let folder = try Folder()
        #expect(folder.route(folder.root.appending(path: "trace.bin").absoluteString) == .reveal(folder.root.appending(path: "trace.bin").path))
    }

    @Test func aScriptNeverOpensWhereverItIs() throws {
        let folder = try Folder()
        for link in [folder.root.appending(path: "fix.command").absoluteString, folder.root.appending(path: "run").absoluteString,
                     "file:///Users/someone/Downloads/fix.command", "file:///Applications/Calculator.app"] {
            guard case .refused = folder.route(link) else { Issue.record("\(link) was not refused"); continue }
        }
    }

    @Test func aFileOutsideTheDocsFoldersIsRefused() throws {
        let folder = try Folder()
        for link in [folder.outside.appending(path: "notes.md").absoluteString, "file:///etc/hosts",
                     folder.root.absoluteString + "../elsewhere/notes.md", folder.root.appending(path: "away.md").absoluteString] {
            guard case .refused = folder.route(link) else { Issue.record("\(link) was not refused"); continue }
        }
    }

    @Test func aMarkdownLinkToACommandFileOpensNothing() throws {
        let folder = try Folder()
        let text = try AttributedString(markdown: "[the fix](file:///Users/someone/Downloads/fix.command)")
        let link = try #require(text.runs.compactMap(\.link).first)
        guard case .refused = LinkPolicy.route(link, roots: [folder.root.path]) else { Issue.record("a .command link would open"); return }
    }
}
