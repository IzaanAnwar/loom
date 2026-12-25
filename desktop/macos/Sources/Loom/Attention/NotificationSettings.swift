import AppKit
import SwiftUI

/// Settings › Notifications: whether macOS lets loom notify, which kinds of news do, and the Dock badge.
struct NotificationSettings: View {
    private var attention: Attention? { Attention.current }

    var body: some View {
        if let attention {
            SettingsGroup(title: "Notifications", note: "Each ask notifies once, grouped by its item. Focus decides when they show.") {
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
                    }
                }
                SettingsLine(title: "Show the count on the Dock icon", detail: "How many things need you, on loom’s icon.") {
                    Toggle("Show the count on the Dock icon", isOn: Binding(get: { attention.showsBadge }, set: { attention.showsBadge = $0 }))
                        .toggleStyle(.switch)
                        .labelsHidden()
                }
            }
            .task { await attention.recheck() }
            .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
                Task { await attention.recheck() }
            }
        }
    }

    @ViewBuilder
    private func permission(_ attention: Attention) -> some View {
        switch attention.permission {
        case .allowed:
            SettingsLine(title: "Notifications are on", detail: "Turn them off for loom in System Settings › Notifications.") { EmptyView() }
        case .denied:
            SettingsLine(title: "Notifications are off for loom", detail: "macOS holds them back until you allow loom in System Settings.") {
                Button("Open System Settings") { NSWorkspace.shared.open(Self.systemSettings) }.buttonStyle(.secondary)
            }
        case .notAsked:
            SettingsLine(title: "loom hasn’t asked to notify you yet", detail: "It asks once, the first time something needs you.") {
                ActionButton("Allow Notifications", help: "macOS asks you once") { await attention.allow() }.buttonStyle(.secondary)
            }
        case .unknown:
            SettingsLine(title: "Notifications need loom opened as an app", detail: "A build run outside Loom.app can’t notify.") { EmptyView() }
        }
    }

    private static let systemSettings = URL(string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension")!
}
