// Room's world: loom town from desktop/town in a web view, so WebGL draws through Metal; a home's inside is the
// office. Its files come from the app's resources, never a server; its calls go to loom's core through the
// window's client, as the owner, like every other page's actions.
import IOKit.ps
import SwiftUI
import WebKit

struct RoomOffice: View {
    let model: TodayModel
    /// The session whose conversation the dock shows: the town lights its resident.
    var focus: String?
    /// Something the dock's head asks of the town: pick a helper, step inside, let loom place a home.
    var ask: TownAsk?
    /// The resident the town shows picked, for the dock's head; nil when none is.
    var picked: (TownPick?) -> Void = { _ in }
    /// Opens a session's conversation in the dock: a click on a resident.
    let open: (String) -> Void
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        if OfficeFiles.root.map({ FileManager.default.fileExists(atPath: $0.appending(path: "index.html").path) }) == true {
            OfficeWeb(model: model, night: scheme == .dark, reduced: reduceMotion, wakes: model.refreshCount, focus: focus, ask: ask, picked: picked, open: open)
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
    let focus: String?
    let ask: TownAsk?
    let picked: (TownPick?) -> Void
    let open: (String) -> Void

    func makeCoordinator() -> OfficeHost { OfficeHost(model: model) }

    func makeNSView(context: Context) -> WKWebView {
        context.coordinator.open = open
        context.coordinator.picked = picked
        return context.coordinator.makeView(night: night, reduced: reduced)
    }

    func updateNSView(_ view: WKWebView, context: Context) {
        context.coordinator.open = open
        context.coordinator.picked = picked
        context.coordinator.update(night: night, reduced: reduced, wakes: wakes)
        context.coordinator.focus(focus)
        context.coordinator.ask(ask)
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

/// Something the dock's head asks of the town, once per `seq`: pick a resident (a helper, the lead), step inside its
/// home, or let loom place a home the owner moved.
struct TownAsk: Equatable {
    enum Kind: String { case pick, inside, unpin }
    let seq: Int
    let kind: Kind
    let resident: String
}

/// The web view's side of the bridge: answers the office's calls and tells it when loom changed.
final class OfficeHost: NSObject, WKScriptMessageHandler, WKNavigationDelegate {
    static let handler = "room"
    let model: TodayModel
    var open: (String) -> Void = { _ in }
    var picked: (TownPick?) -> Void = { _ in }
    private weak var web: WKWebView?
    private var look: (night: Bool, reduced: Bool)?
    private var wakes: Int?
    private let files = OfficeSchemeHandler()
    private var tick: Timer?
    private var power: (any NSObjectProtocol)?
    private var flights = OfficeFlights()
    private var crashes = OfficeCrashes()
    /// Where the owner's town settings are kept.
    var store: UserDefaults = .standard

    init(model: TodayModel) {
        self.model = model
    }

    func makeView(night: Bool, reduced: Bool) -> WKWebView {
        let config = WKWebViewConfiguration()
        config.setURLSchemeHandler(files, forURLScheme: OfficeFiles.scheme)
        config.userContentController.add(self, contentWorld: .page, name: Self.handler)
        // the office keeps nothing between launches: no cookies, no storage
        config.websiteDataStore = .nonPersistent()
        let web = TownWebView(frame: .zero, configuration: config)
        web.navigationDelegate = self
        web.underPageBackgroundColor = .windowBackgroundColor
        web.setAccessibilityLabel("loom town")
        self.web = web
        look = (night, reduced)
        web.load(URLRequest(url: page(night: night, reduced: reduced)))
        // the hour once a minute, never per frame; the power state when it changes
        tick = Timer.scheduledTimer(withTimeInterval: 60, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.sendClock() }
        }
        // the minute need not be exact: macOS may group the wake with others
        tick?.tolerance = 5
        power = NotificationCenter.default.addObserver(forName: .NSProcessInfoPowerStateDidChange, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.sendClock() }
        }
        return web
    }

    private func page(night: Bool, reduced: Bool, stopped: Bool = false) -> URL {
        OfficeFiles.page(night: night, reduced: reduced, prefs: OfficePrefs(store: store), clock: Self.clock(), stopped: stopped)
    }

    /// The hour now and the power state: on battery when the Mac draws from its battery.
    static func clock(at date: Date = .now) -> OfficeClock {
        var battery = false
        if let info = IOPSCopyPowerSourcesInfo()?.takeRetainedValue(), let source = IOPSGetProvidingPowerSourceType(info)?.takeUnretainedValue() {
            battery = (source as String) == kIOPMBatteryPowerKey
        }
        return OfficeClock(hour: OfficeClock.hour(of: date), battery: battery, lowPower: ProcessInfo.processInfo.isLowPowerModeEnabled)
    }

    private func sendClock() {
        let c = Self.clock()
        run("window.loomOffice && window.loomOffice.clock(hour, battery, lowPower)", ["hour": c.hour, "battery": c.battery, "lowPower": c.lowPower])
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

    private var focused: String?

    /// Lights the resident of `session` in the town, once per change.
    func focus(_ session: String?) {
        // no session (Everyone) forgets the last, so picking the same one again still flies to it
        guard let session else { focused = nil; return }
        guard session != focused else { return }
        focused = session
        run("window.loomTown && window.loomTown.focus(session)", ["session": session])
    }

    private var asked = 0

    /// Passes the dock head's ask to the town, once.
    func ask(_ ask: TownAsk?) {
        guard let ask, ask.seq != asked else { return }
        asked = ask.seq
        run("window.loomTown && window.loomTown.act(kind, resident)", ["kind": ask.kind.rawValue, "resident": ask.resident])
    }

    func tearDown(_ view: WKWebView) {
        view.configuration.userContentController.removeScriptMessageHandler(forName: Self.handler, contentWorld: .page)
        view.navigationDelegate = nil
        tick?.invalidate()
        tick = nil
        if let power { NotificationCenter.default.removeObserver(power) }
        power = nil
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
        // the owner reopens a town that stopped after its process died too often
        if call.op == .reopen {
            crashes.reset()
            let look = look ?? (false, false)
            web?.load(URLRequest(url: page(night: look.night, reduced: look.reduced)))
            return
        }
        // the town's settings stay in the app; loom's core never sees them
        if call.op == .prefs {
            OfficePrefs.keep(call.args, in: store)
            answer(call.id, .value(["kept": true]))
            return
        }
        if call.op == .clear {
            clear(call)
            return
        }
        // the town picked a resident: its facts go to the dock's head
        if call.op == .picked {
            if case .object(let args) = call.args, case .success(let pick) = TownPick.read(args) { picked(pick) }
            return
        }
        // an Esc the town had nothing to close for closes the conversation dock; with none open it does nothing
        if call.op == .escape {
            store.set(false, forKey: Preference.roomDockShown.rawValue)
            return
        }
        guard let op = call.op.loom else { return }
        guard let client = model.client else {
            answer(call.id, .failure("loom is not open yet"))
            return
        }
        guard flights.begin(call.op) else {
            answer(call.id, .failure("\(call.op.rawValue): one call at a time"))
            return
        }
        Task {
            defer { flights.end(call.op) }
            do {
                let value: JSON = try await client.call(op, arguments: call.args)
                answer(call.id, .value(value))
                if call.op.writes { model.readAgain() }
            } catch {
                answer(call.id, .failure(error.localizedDescription))
            }
        }
    }

    /// A roadblock's clear: the app opens where it is done, or sets one more builder as Settings would.
    private func clear(_ call: OfficeCall) {
        guard case .string(let op) = call.args["op"], case .object(let args) = call.args["args"],
              case .success(let target) = OfficeClear.read(op, args)
        else { return answer(call.id, .failure("the town can't clear that")) }
        switch target {
        case .ask(let id):
            model.showAsk(id)
        case .item(let id):
            model.select(.agent(id))
        case .needsYou:
            model.page = .today
        case .coordination:
            model.insightsTab = .coordination
            model.page = .insights
        case .settings:
            model.openSettings()
        case .builders(let n, let why):
            guard let client = model.client else { return answer(call.id, .failure("loom is not open yet")) }
            var args: [String: JSON] = ["builders": .number(Double(n))]
            if let why { args["why"] = .string(why) }
            Task {
                do {
                    let value: JSON = try await client.call(.capacitySet, arguments: JSON.object(args))
                    answer(call.id, .value(value))
                    model.readAgain()
                } catch {
                    answer(call.id, .failure(error.localizedDescription))
                }
            }
            return
        }
        answer(call.id, .value(["shown": true]))
    }

    /// Only the office's own pages load; a link anywhere else opens nothing in here.
    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
        action.request.url?.scheme == OfficeFiles.scheme ? .allow : .cancel
    }

    /// The page's process died (memory pressure or a crash): load the town again, with the current look, at most
    /// three times in ten minutes; after that it opens stopped, as the list with a Reopen button.
    /// A page loaded again (a reopen, a crash) lights the dock's resident again.
    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        if let focused { run("window.loomTown && window.loomTown.focus(session)", ["session": focused]) }
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        let look = look ?? (false, false)
        let again = crashes.reload(at: .now)
        webView.load(URLRequest(url: page(night: look.night, reduced: look.reduced, stopped: !again)))
    }

    private func answer(_ id: Int, _ answer: OfficeAnswer) {
        run("window.loomRoom && window.loomRoom.reply(JSON.parse(text))", ["text": OfficeBridge.reply(id: id, answer)])
    }

    /// Runs a fixed script with its values passed as arguments, never spliced into the script.
    private func run(_ script: String, _ arguments: [String: Any] = [:]) {
        web?.callAsyncJavaScript(script, arguments: arguments, in: nil, in: .page, completionHandler: nil)
    }
}

/// The town's web view keeps Esc: the town closes its own panels with it, and an Esc it let through must never reach
/// the window, where it would leave full screen.
final class TownWebView: WKWebView {
    override func cancelOperation(_ sender: Any?) {}

    /// Room opened: the town takes the keyboard, so its keys and Esc work at once.
    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        guard let window else { return }
        DispatchQueue.main.async { [weak self] in
            guard let self, self.window === window else { return }
            window.makeFirstResponder(self)
        }
    }
}
