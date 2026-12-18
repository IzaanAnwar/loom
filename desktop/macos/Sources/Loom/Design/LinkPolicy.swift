import AppKit
import SwiftUI

/// What a click on a link may do, for every link in the app: in messages, asks, descriptions, documents, PDFs and the
/// pull request buttons. Agents write that text and copy it from the web, so a link is a request, never a command.
/// - A web page or an email address opens in its app, and a loom link in Loom.
/// - A file in a folder Docs reads opens in Docs when Docs can show it, and is shown in Finder otherwise; a program, a
///   script or a package is never opened, wherever it is.
/// - Anything else is refused, and the window says so.
nonisolated enum LinkPolicy {
    enum Route: Equatable {
        case system
        case loom
        case document(String)
        case reveal(String)
        case refused(String)
    }

    /// What Docs shows itself, as a page: words, tables, pictures, PDFs, and HTML as its source.
    static let documentKinds: Set<String> = [
        "md", "markdown", "txt", "log", "csv", "tsv", "json", "yaml", "yml", "toml", "png", "jpg", "jpeg", "gif", "heic", "webp",
        "pdf", "html", "htm",
    ]

    /// What runs when macOS opens it: apps, scripts, installers and the like.
    static let runnableKinds: Set<String> = [
        "app", "command", "tool", "terminal", "workflow", "action", "scpt", "scptd", "applescript", "sh", "zsh", "bash", "csh", "ksh",
        "fish", "py", "rb", "pl", "pkg", "mpkg", "dmg", "jar", "webloc", "inetloc", "fileloc", "url", "prefpane", "saver", "kext",
        "plugin", "bundle", "framework", "dylib", "so", "exe", "msi",
    ]

    /// Where `url` may go, given the folders Docs reads.
    static func route(_ url: URL, roots: [String]) -> Route {
        switch url.scheme?.lowercased() {
        case "http", "https", "mailto":
            return .system
        case "loom":
            return .loom
        case "file":
            let file = url.standardizedFileURL.resolvingSymlinksInPath()
            let kind = file.pathExtension.lowercased()
            if runnableKinds.contains(kind) || isProgram(file) {
                return .refused("It links to a program or a script, which Loom never opens.")
            }
            guard roots.contains(where: { contains(root: $0, file.path) }) else {
                return .refused("Loom opens files only from the folders Docs reads.")
            }
            return documentKinds.contains(kind) ? .document(file.path) : .reveal(file.path)
        case let scheme?:
            return .refused("Loom doesn’t open \(scheme): links.")
        case nil:
            return .refused("It doesn’t say where it goes.")
        }
    }

    /// Follows `url` as `route` allows.
    @MainActor static func open(_ url: URL, in model: TodayModel) async {
        let roots = url.isFileURL ? await model.documentFolders() : []
        switch route(url, roots: roots) {
        case .system: NSWorkspace.shared.open(url)
        case .loom: await model.open(url)
        case .document(let path): model.openDocument(path)
        case .reveal(let path): NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)])
        case .refused(let why): model.notice = "Loom didn’t open that link. \(why)"
        }
    }

    /// Opens a web address loom itself gives, such as a sign-in page, where no window's model is at hand: only what
    /// `route` sends to the browser goes out.
    @MainActor @discardableResult static func openWeb(_ url: URL) -> Bool {
        guard route(url, roots: []) == .system else { return false }
        return NSWorkspace.shared.open(url)
    }

    /// The action every SwiftUI link in a window goes through.
    @MainActor static func action(_ model: TodayModel) -> OpenURLAction {
        OpenURLAction { url in
            Task { await open(url, in: model) }
            return .handled
        }
    }

    private static func contains(root: String, _ path: String) -> Bool {
        let folder = URL(fileURLWithPath: root).standardizedFileURL.resolvingSymlinksInPath().path
        return path == folder || path.hasPrefix(folder.hasSuffix("/") ? folder : folder + "/")
    }

    /// A bundle, or a file anyone may run.
    private static func isProgram(_ file: URL) -> Bool {
        let values = try? file.resourceValues(forKeys: [.isPackageKey, .isExecutableKey, .isDirectoryKey])
        return values?.isPackage == true || (values?.isExecutable == true && values?.isDirectory != true)
    }
}
