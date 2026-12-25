import AppKit
import Observation

/// Where loom's news goes on this Mac: notifications and the Dock badge. The app's own is `SystemAlerts`; a test
/// records instead, so no test ever posts to the desktop.
protocol AlertOutlet: AnyObject {
    func post(_ alert: Alert)
    func post(more count: Int)
    /// Takes away delivered notifications whose ask is no longer open.
    func withdraw(_ keys: [String])
    func badge(_ label: String?)
    /// Whether macOS lets loom notify, asking the owner the first time only.
    func permission(ask: Bool) async -> AlertPermission
    func listen(_ handle: @escaping @MainActor (AlertResponse) async -> Void)
}

/// Whether loom may notify, as macOS says.
nonisolated enum AlertPermission: Equatable, Sendable {
    case unknown, notAsked, allowed, denied
}

/// The owner's choice on a notification.
nonisolated struct AlertResponse: Equatable, Sendable {
    enum Choice: String, Sendable { case approve, notNow, open }

    let choice: Choice
    let ask: String?
    let session: String?
}

/// Follows the app's one model and tells the owner what needs him: a notification for each new prod, security or
/// gate ask and each agent stuck on him, and the Needs you count on the Dock icon. It reads nothing itself, so it
/// costs no read beyond the window's own.
@MainActor
@Observable
final class Attention {
    private let model: TodayModel
    @ObservationIgnored private let outlet: any AlertOutlet
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private var ledger: AlertLedger
    /// The keys open at the last read, so a closed ask's notification can be taken away.
    @ObservationIgnored private var open: Set<String> = []
    /// Opens the main window; set by a view that can, since a closed window has none.
    @ObservationIgnored var openMain: () -> Void = {}
    private(set) var permission = AlertPermission.unknown
    /// The app's own, for Settings, which opens with no way to be handed it.
    static weak var current: Attention?

    init(model: TodayModel, outlet: any AlertOutlet, defaults: UserDefaults = .standard) {
        self.model = model
        self.outlet = outlet
        self.defaults = defaults
        ledger = AlertLedger(stored: defaults.stringArray(forKey: Preference.alertsSeen.rawValue))
        let stored = defaults.string(forKey: Preference.alertsOff.rawValue) ?? ""
        off = Set(stored.split(separator: ",").compactMap { AlertKind(rawValue: String($0)) })
        showsBadge = defaults.object(forKey: Preference.dockBadge.rawValue) as? Bool ?? true
    }

    /// Starts following the model and answering notifications.
    func start() {
        outlet.listen { [weak self] response in await self?.handle(response) }
        follow()
        update()
        Task { permission = await outlet.permission(ask: false) }
    }

    /// The kinds the owner switched off in Settings.
    var off: Set<AlertKind> {
        didSet { defaults.set(AlertKind.allCases.filter(off.contains).map(\.rawValue).joined(separator: ","), forKey: Preference.alertsOff.rawValue) }
    }

    /// Whether the Dock icon shows the count; on unless he turned it off.
    var showsBadge: Bool {
        didSet {
            defaults.set(showsBadge, forKey: Preference.dockBadge.rawValue)
            update()
        }
    }

    /// Asks macOS to let loom notify, from Settings.
    func allow() async {
        permission = await outlet.permission(ask: true)
    }

    /// Re-reads macOS's answer, which the owner may have changed in System Settings.
    func recheck() async {
        permission = await outlet.permission(ask: false)
    }

    private func follow() {
        withObservationTracking {
            _ = model.snapshot
            _ = model.liveSessions
        } onChange: { [weak self] in
            Task { @MainActor in
                self?.update()
                self?.follow()
            }
        }
    }

    /// One pass over what the model read last: the badge, new notifications, and closed asks' notifications away.
    func update() {
        outlet.badge(showsBadge ? NeedsYouCount.badge(model.snapshot) : nil)
        guard let board = model.snapshot, board.owner, board.hidden == nil else { return }
        let alerts = Alerts.make(board, sessions: model.liveSessions)
        let now = Set(alerts.map(\.key))
        let closed = open.subtracting(now)
        open = now
        if !closed.isEmpty { outlet.withdraw(Array(closed)) }
        let fresh = ledger.take(alerts, off: off)
        defaults.set(ledger.seen, forKey: Preference.alertsSeen.rawValue)
        guard !fresh.isEmpty else { return }
        Task {
            // macOS asks the owner once, at the first news worth telling, never at launch.
            permission = await outlet.permission(ask: true)
            guard permission == .allowed else { return }
            let (each, more) = AlertLedger.split(fresh)
            each.forEach(outlet.post)
            if more > 0 { outlet.post(more: more) }
        }
    }

    /// Approve sends a plain gate's approval at once; a gate behind Touch ID opens loom at the ask and asks for it
    /// there. Open shows the ask or the agent. Not now leaves it on Needs you.
    func handle(_ response: AlertResponse) async {
        switch response.choice {
        case .notNow:
            return
        case .open:
            show(response)
        case .approve:
            guard let id = response.ask else { return show(response) }
            let ask = model.snapshot?.cards.map(Ask.init(card:)).first { $0.id == id }
            guard let ask, ask.gate != nil else { return show(response) }
            if ask.needsProof { show(response) }
            // A refused answer says why on the ask's card, so he sees it where he can act on it.
            if await !model.answer(id, "Approve") { show(response) }
        }
    }

    private func show(_ response: AlertResponse) {
        if let id = response.ask {
            model.showAsk(id)
        } else if let session = response.session {
            model.showAgent(session)
        }
        openMain()
        NSApplication.shared.activate()
    }
}
