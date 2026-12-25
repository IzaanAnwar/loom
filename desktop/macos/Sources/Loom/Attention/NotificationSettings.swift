import AppKit
import SwiftUI

/// Settings › Notifications: whether macOS lets loom notify and which kinds of news do; the Dock badge and the menu
/// bar mark.
struct NotificationSettings: View {
    @AppStorage(Preference.menuBarShown.rawValue) private var menuBarShown = true
    private var attention: Attention? { Attention.current }

    var body: some View {
        SettingsPane(title: SettingsSection.notifications.title, lead: SettingsSection.notifications.lead) {
            if let attention {
                notifications(attention)
                    .task { await attention.recheck() }
                    .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
                        Task { await attention.recheck() }
                    }
            }
            SettingsGroup(title: "Dock and menu bar") {
                if let attention {
                    SettingsLine(title: "Show the count on the Dock icon",
                                 detail: "How many things need you. macOS hides it while badges are off for loom in System Settings › Notifications.") {
                        Toggle("Show the count on the Dock icon", isOn: Binding(get: { attention.showsBadge }, set: { attention.showsBadge = $0 }))
                            .toggleStyle(.switch)
                            .labelsHidden()
                    }
                }
                SettingsLine(title: "Show loom in the menu bar", detail: "The count, the top asks with their answers, full throttle and away.") {
                    Toggle("Show loom in the menu bar", isOn: $menuBarShown)
                        .toggleStyle(.switch)
                        .labelsHidden()
                }
            }
        }
    }

    private func notifications(_ attention: Attention) -> some View {
        let denied = attention.permission == .denied || attention.permission == .unknown
        let note = switch attention.permission {
        case .denied: "These switches work once macOS lets loom notify you."
        case .unknown: "These switches work in loom opened as an app."
        default: "Each ask notifies once, grouped by its item. Focus decides when they show."
        }
        return SettingsGroup(title: "Notifications", note: note) {
            permission(attention)
            ForEach(AlertKind.allCases) { kind in
                SettingsLine(title: kind.title, detail: kind.detail) {
                    Toggle(kind.title, isOn: Binding(
                        get: { !attention.off.contains(kind) },
                        set: { on in
                            if on { attention.off.remove(kind) } else { attention.off.insert(kind) }
                        }
                    ))
                    .toggleStyle(.switch)
                    .labelsHidden()
                    .disabled(denied)
                }
                .accessibilityHint(denied ? "Off until loom may notify you" : "")
            }
        }
    }

    @ViewBuilder
    private func permission(_ attention: Attention) -> some View {
        switch attention.permission {
        case .allowed:
            SettingsLine(title: "Notifications are on", detail: "Sounds, banners and Focus for loom are in System Settings.") { systemSettings }
        case .denied:
            SettingsLine(title: "Notifications are off for loom", detail: "macOS holds them back until you allow loom in System Settings.") {
                systemSettings
            }
        case .notAsked:
            SettingsLine(title: "loom hasn’t asked to notify you yet", detail: "It asks once, the first time something needs you.") {
                ActionButton("Allow Notifications…", help: "macOS asks you once") { await attention.allow() }.buttonStyle(.secondary)
            }
        case .unknown:
            SettingsLine(title: "Notifications need loom opened as an app", detail: "A build run outside Loom.app can’t notify.") { EmptyView() }
        }
    }

    private var systemSettings: some View {
        Button("Open System Settings…") { NSWorkspace.shared.open(Self.systemSettingsURL) }
            .buttonStyle(.secondary)
            .help("Opens loom’s notification settings in System Settings")
    }

    private static let systemSettingsURL = URL(string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension")!
}
