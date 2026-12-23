// The Room page's town: loom town from desktop/town in a web view, so WebGL draws through Metal; a home's inside is
// the office. Its files come from the app's resources, never a server; its calls go to loom's core through the
// window's client, as the owner, like every other page's actions.
import SwiftUI
import WebKit

struct RoomOffice: View {
    let model: TodayModel
    /// Opens a session's conversation: the office's "Open conversation".
    let open: (String) -> Void
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        if OfficeFiles.root.map({ FileManager.default.fileExists(atPath: $0.appending(path: "index.html").path) }) == true {
            OfficeWeb(model: model, night: scheme == .dark, reduced: reduceMotion, wakes: model.refreshCount, open: open)
        } else {
            ContentUnavailableView("The town isn't in this build", systemImage: "cube.transparent",
                                   description: Text("Build the app with build.sh, which bundles the town."))
        }
    }
}

private struct OfficeWeb: NSViewRepresentable {
    let model: TodayModel
    let night: Bool
    let reduced: Bool
    /// Counts what happened in loom: each change wakes the office to read its feed.
    let wakes: Int
    let open: (String) -> Void

    func makeCoordinator() -> OfficeHost { OfficeHost(model: model) }

    func makeNSView(context: Context) -> WKWebView {
        context.coordinator.open = open
        return context.coordinator.makeView(night: night, reduced: reduced)
    }

    func updateNSView(_ view: WKWebView, context: Context) {
        context.coordinator.open = open
        context.coordinator.update(night: night, reduced: reduced, wakes: wakes)
    }

    static func dismantleNSView(_ view: WKWebView, coordinator: OfficeHost) {
        coordinator.tearDown(view)
    }
}

/// Serves the office's files from the app's resources.
private final class OfficeSchemeHandler: NSObject, WKURLSchemeHandler {
    func webView(_ webView: WKWebView, start task: any WKURLSchemeTask) {
        guard let url = task.request.url, let root = OfficeFiles.root, let file = OfficeFiles.file(for: url, root: root),
              let data = try? Data(contentsOf: file),
              let response = HTTPURLResponse(url: url, statusCode: 200, httpVersion: "HTTP/1.1", headerFields: [
                  "Content-Type": OfficeFiles.type(of: file), "Content-Security-Policy": OfficeFiles.policy, "Cache-Control": "no-store",
              ])
        else {
            task.didFailWithError(URLError(.fileDoesNotExist))
            return
        }
        task.didReceive(response)
        task.didReceive(data)
        task.didFinish()
    }

    func webView(_ webView: WKWebView, stop task: any WKURLSchemeTask) {}
}

/// The web view's side of the bridge: answers the office's calls and tells it when loom changed.
final class OfficeHost: NSObject, WKScriptMessageHandler, WKNavigationDelegate {
    static let handler = "room"
    let model: TodayModel
    var open: (String) -> Void = { _ in }
    private weak var web: WKWebView?
    private var look: (night: Bool, reduced: Bool)?
    private var wakes: Int?
    private let files = OfficeSchemeHandler()

    init(model: TodayModel) {
        self.model = model
    }

    func makeView(night: Bool, reduced: Bool) -> WKWebView {
        let config = WKWebViewConfiguration()
        config.setURLSchemeHandler(files, forURLScheme: OfficeFiles.scheme)
        config.userContentController.add(self, contentWorld: .page, name: Self.handler)
        // the office keeps nothing between launches: no cookies, no storage
        config.websiteDataStore = .nonPersistent()
        let web = WKWebView(frame: .zero, configuration: config)
        web.navigationDelegate = self
        web.underPageBackgroundColor = .windowBackgroundColor
        web.setAccessibilityLabel("loom town")
        self.web = web
        look = (night, reduced)
        web.load(URLRequest(url: OfficeFiles.page(night: night, reduced: reduced)))
        return web
    }

    func update(night: Bool, reduced: Bool, wakes count: Int) {
        if look.map({ $0.night != night || $0.reduced != reduced }) == true {
            look = (night, reduced)
            run("window.loomOffice && window.loomOffice.look(night, reduced)", ["night": night, "reduced": reduced])
        }
        if wakes != count {
            if wakes != nil { run("window.loomRoom && window.loomRoom.wake()") }
            wakes = count
        }
    }

    func tearDown(_ view: WKWebView) {
        view.configuration.userContentController.removeScriptMessageHandler(forName: Self.handler, contentWorld: .page)
        view.navigationDelegate = nil
    }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard message.frameInfo.isMainFrame, message.frameInfo.securityOrigin.protocol == OfficeFiles.scheme else { return }
        let call: OfficeCall
        do {
            call = try OfficeBridge.read(message.body)
        } catch {
            if let id = error.id { answer(id, .failure(error.message)) }
            return
        }
        if call.op == .open {
            if let session = call.args["session"].string { open(session) }
            return
        }
        guard let client = model.client else {
            answer(call.id, .failure("loom is not open yet"))
            return
        }
        Task {
            do {
                let value: JSON = try await client.call(call.op.rawValue, arguments: call.args)
                answer(call.id, .value(value))
                if call.op.writes { model.readAgain() }
            } catch {
                answer(call.id, .failure(error.localizedDescription))
            }
        }
    }

    /// Only the office's own pages load; a link anywhere else opens nothing in here.
    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
        action.request.url?.scheme == OfficeFiles.scheme ? .allow : .cancel
    }

    /// The page's process died (memory pressure or a crash): load the office again, with the current look.
    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        let look = look ?? (false, false)
        webView.load(URLRequest(url: OfficeFiles.page(night: look.night, reduced: look.reduced)))
    }

    private func answer(_ id: Int, _ answer: OfficeAnswer) {
        run("window.loomRoom && window.loomRoom.reply(JSON.parse(text))", ["text": OfficeBridge.reply(id: id, answer)])
    }

    /// Runs a fixed script with its values passed as arguments, never spliced into the script.
    private func run(_ script: String, _ arguments: [String: Any] = [:]) {
        web?.callAsyncJavaScript(script, arguments: arguments, in: nil, in: .page, completionHandler: nil)
    }
}
