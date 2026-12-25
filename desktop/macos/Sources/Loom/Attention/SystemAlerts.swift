import AppKit
@preconcurrency import UserNotifications

/// Notifications through macOS and the count on the Dock icon. Each notification is known by its alert's key, so
/// the same ask never posts twice and its notification can be taken away once it closes. They come at the normal
/// level, so Focus decides when they show.
final class SystemAlerts: AlertOutlet {
    private let center = UNUserNotificationCenter.current()
    private let relay = NotificationRelay()

    /// Only an app bundle can notify; a bare binary (a test, `swift run`) gets nothing.
    static var available: Bool { Bundle.main.bundleURL.pathExtension == "app" && Bundle.main.bundleIdentifier != nil }

    init() {
        center.delegate = relay
        center.setNotificationCategories(Category.all)
    }

    func post(_ alert: Alert) {
        let content = UNMutableNotificationContent()
        content.title = alert.title
        content.subtitle = alert.subtitle
        content.body = alert.body
        content.threadIdentifier = alert.thread
        content.categoryIdentifier = Category.of(alert.approval)
        content.interruptionLevel = .active
        content.sound = alert.kind == .agent ? nil : .default
        content.userInfo = ["ask": alert.ask ?? "", "session": alert.session ?? ""]
        center.add(UNNotificationRequest(identifier: alert.key, content: content, trigger: nil))
    }

    func post(more count: Int) {
        let content = UNMutableNotificationContent()
        content.title = "\(count) more need you"
        content.body = "Open loom to see them on Needs you."
        content.threadIdentifier = Attention.moreKey
        content.categoryIdentifier = Category.open
        content.interruptionLevel = .active
        center.add(UNNotificationRequest(identifier: Attention.moreKey, content: content, trigger: nil))
    }

    func withdraw(_ keys: [String]) {
        center.removeDeliveredNotifications(withIdentifiers: keys)
    }

    func delivered() async -> [String] {
        await center.deliveredNotifications().map(\.request.identifier)
    }

    func badge(_ label: String?) {
        NSApplication.shared.dockTile.badgeLabel = label
    }

    func permission(ask: Bool) async -> AlertPermission {
        let status = await center.notificationSettings().authorizationStatus
        if status == .notDetermined && ask {
            let granted = (try? await center.requestAuthorization(options: [.alert, .sound, .badge])) ?? false
            return granted ? .allowed : .denied
        }
        switch status {
        case .notDetermined: return .notAsked
        case .denied: return .denied
        default: return .allowed
        }
    }

    func listen(_ handle: @escaping @MainActor (AlertResponse) async -> Void) {
        relay.handle = handle
    }

    /// The actions each kind of notification offers.
    private enum Category {
        static let approve = "loom.approve"
        static let approveWithProof = "loom.approve.proof"
        static let open = "loom.open"

        static func of(_ approval: AlertApproval) -> String {
            switch approval {
            case .none: open
            case .direct: approve
            case .withProof: approveWithProof
            }
        }

        static var all: Set<UNNotificationCategory> {
            let notNow = UNNotificationAction(identifier: AlertResponse.Choice.notNow.rawValue, title: "Not Now")
            let open = UNNotificationAction(identifier: AlertResponse.Choice.open.rawValue, title: "Open", options: .foreground)
            let approve = UNNotificationAction(identifier: AlertResponse.Choice.approve.rawValue, title: "Approve",
                                               options: .authenticationRequired)
            // Touch ID needs loom in front: this Approve opens it at the ask and asks there.
            let approveWithProof = UNNotificationAction(identifier: AlertResponse.Choice.approve.rawValue, title: "Approve with Touch ID…",
                                                        options: [.foreground, .authenticationRequired])
            return [
                UNNotificationCategory(identifier: Self.approve, actions: [approve, notNow, open], intentIdentifiers: []),
                UNNotificationCategory(identifier: Self.approveWithProof, actions: [approveWithProof, notNow, open], intentIdentifiers: []),
                UNNotificationCategory(identifier: Self.open, actions: [open, notNow], intentIdentifiers: []),
            ]
        }
    }
}

/// macOS's calls about notifications, passed to the main actor as plain values.
private nonisolated final class NotificationRelay: NSObject, UNUserNotificationCenterDelegate, @unchecked Sendable {
    var handle: (@MainActor (AlertResponse) async -> Void)?

    func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        let info = response.notification.request.content.userInfo
        let choice: AlertResponse.Choice = switch response.actionIdentifier {
        case AlertResponse.Choice.approve.rawValue: .approve
        case AlertResponse.Choice.notNow.rawValue, UNNotificationDismissActionIdentifier: .notNow
        default: .open
        }
        let ask = info["ask"] as? String ?? "", session = info["session"] as? String ?? ""
        let reply = AlertResponse(choice: choice, ask: ask.isEmpty ? nil : ask, session: session.isEmpty ? nil : session)
        guard let handle else { return }
        await handle(reply)
    }

    /// With loom in front, Needs you already shows it: the notification goes to the list without a banner.
    func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification) async
        -> UNNotificationPresentationOptions {
        [.list]
    }
}

/// Nothing goes anywhere: for a run outside an app bundle, where macOS has no notifications to give.
final class NoAlerts: AlertOutlet {
    func post(_ alert: Alert) {}
    func post(more count: Int) {}
    func withdraw(_ keys: [String]) {}
    func delivered() async -> [String] { [] }
    func badge(_ label: String?) {}
    func permission(ask: Bool) async -> AlertPermission { .unknown }
    func listen(_ handle: @escaping @MainActor (AlertResponse) async -> Void) {}
}
