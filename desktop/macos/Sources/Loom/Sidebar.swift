// Sidebar adapted from OpenBoard's SidebarView.swift (MIT). See THIRD_PARTY_NOTICES.md.
import AppKit
import SwiftUI

enum Sidebar {
    static let defaultWidth = 232.0
    static let widths = 200.0...320.0
    /// Room for the window's close, minimize and zoom buttons at the top left.
    static let trafficLightsWidth = 78.0
    static let titleBarRowHeight = 38.0
}

/// The sidebar on the system's sidebar material: the repo menu, search (⌘K), the five places, and who this is with
/// the hub's state and Settings at the foot.
struct SidebarView: View {
    let model: TodayModel
    @AppStorage(SettingKey.themeTint) private var tint: ThemeTint = .off
    @Environment(\.colorScheme) private var systemScheme

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 6) {
                Color.clear.frame(width: Sidebar.trafficLightsWidth - 16)
                SidebarToggle(model: model)
                Spacer()
            }
            .frame(height: Sidebar.titleBarRowHeight)
            .contentShape(Rectangle())
            .gesture(WindowDragGesture())
            VStack(alignment: .leading, spacing: 8) {
                RepoMenu(model: model)
                SearchButton { model.search = true }
            }
            VStack(alignment: .leading, spacing: 2) {
                ForEach(Destination.allCases) { page in
                    SidebarRow(
                        title: page.title, symbol: page.symbol, detail: detail(for: page),
                        isBadge: page == .today, isLocked: page == .today && model.snapshot?.hidden != nil,
                        isSelected: model.page == page
                    ) { model.page = page }
                    .help("\(page.title) (⌘\(String(page.shortcut.character)))")
                }
            }
            Spacer(minLength: 0)
            SidebarFoot(model: model)
        }
        .padding(.horizontal, 10)
        .padding(.bottom, 10)
        .environment(\.colorScheme, model.spaceScheme(tint: tint) ?? systemScheme)
    }

    private func detail(for page: Destination) -> String? {
        switch page {
        case .today:
            guard let count = model.snapshot.map(\.needsYouCount), count > 0 else { return nil }
            return "\(count)"
        case .agents:
            return model.liveSessions.isEmpty ? nil : "\(model.liveSessions.count) live"
        case .room:
            return model.roomUnread > 0 ? "\(model.roomUnread)" : nil
        default:
            return nil
        }
    }
}

/// Which repo every page shows: all of them, or one. It replaces the old space bar.
private struct RepoMenu: View {
    let model: TodayModel

    var body: some View {
        Menu {
            Button("All repos") { model.shell.spaceKey = nil }
            if !model.shell.spaces.isEmpty { Divider() }
            ForEach(model.shell.spaces) { space in
                Button(space.name) { model.shell.spaceKey = space.key }
            }
        } label: {
            HStack(spacing: 8) {
                let name = model.shell.space?.name ?? "All repos"
                Text(String((model.shell.space?.name ?? "L").prefix(1)).uppercased())
                    .font(.system(size: 11, weight: .bold))
                    .foregroundStyle(Ink.window)
                    .frame(width: 20, height: 20)
                    .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(Ink.label))
                Text(name).font(.system(size: 13, weight: .semibold)).foregroundStyle(Ink.label).lineLimit(1)
                Spacer(minLength: 4)
                Image(systemName: "chevron.up.chevron.down").font(.system(size: 9, weight: .semibold)).foregroundStyle(Ink.tertiary)
            }
            .padding(.horizontal, 8)
            .frame(height: 30)
            .contentShape(Rectangle())
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .help("Show one repo or all of them")
        .accessibilityLabel("Repo: \(model.shell.space?.name ?? "All repos")")
    }
}

/// Who this is, whether the hub is reachable, and Settings.
private struct SidebarFoot: View {
    let model: TodayModel

    var body: some View {
        HStack(spacing: 8) {
            Avatar(name: model.me.name.isEmpty ? "You" : model.me.name, size: 28)
            VStack(alignment: .leading, spacing: 1) {
                Text(model.me.name).font(TextStyle.headline).foregroundStyle(Ink.label).lineLimit(1)
                HStack(spacing: 4) {
                    Circle().fill(model.sharedError == nil ? Ink.live : Ink.tertiary).frame(width: 6, height: 6)
                    Text(model.sharedError == nil ? "Hub connected" : "No hub linked").font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                }
                .help(model.sharedError ?? "The shared board is up to date with the hub")
            }
            Spacer(minLength: 4)
            IconButton("gearshape", help: "Settings (⌘,)") { SettingsLink.open() }
        }
        .padding(8)
        .overlay(alignment: .top) { Rectangle().fill(Ink.line).frame(height: 1) }
    }
}

/// Opens the Settings window, as ⌘, does.
enum SettingsLink {
    @MainActor
    static func open() {
        NSApp.activate()
        NSApp.sendAction(Selector(("showSettingsWindow:")), to: nil, from: nil)
    }
}

/// A sidebar line with an icon, a title and an optional count. The open one sits on a grey fill, its icon in the
/// accent.
struct SidebarRow: View {
    let title: String
    let symbol: String
    var detail: String?
    /// The count is the needs-you badge, not a plain number.
    var isBadge = false
    /// A lock instead of the count: this window hides the owner's decisions.
    var isLocked = false
    /// Colors the icon, for labels.
    var tint: Color?
    let isSelected: Bool
    let action: () -> Void
    @State private var isHovered = false

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: symbol)
                .font(.system(size: tint == nil ? 13 : 8))
                .frame(width: 18)
                .foregroundStyle(tint.map { AnyShapeStyle($0) } ?? (isSelected ? AnyShapeStyle(Ink.accent) : AnyShapeStyle(Ink.secondary)))
            Text(title).font(.system(size: 13, weight: .medium)).lineLimit(1)
            Spacer(minLength: 4)
            if isLocked {
                Image(systemName: "lock.fill").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.tertiary)
                    .help("Your decisions are hidden in this window")
            } else if let detail, isBadge {
                Text(detail)
                    .font(.system(size: 11, weight: .bold).monospacedDigit())
                    .foregroundStyle(Ink.onBadge)
                    .padding(.horizontal, 6)
                    .frame(minWidth: 20, minHeight: 18)
                    .background(Capsule().fill(Ink.badge))
                    .accessibilityLabel("\(detail) need you")
            } else if let detail {
                Text(detail).font(.system(size: 12, weight: .medium).monospacedDigit()).foregroundStyle(Ink.tertiary)
            }
        }
        .padding(.horizontal, 8)
        .frame(height: 30)
        .background {
            RoundedRectangle(cornerRadius: Radius.control, style: .continuous)
                .fill(Color(white: 0.5, opacity: isSelected ? 0.20 : isHovered ? 0.10 : 0))
        }
        .contentShape(Rectangle())
        .onTapGesture(perform: action)
        .onHover { isHovered = $0 }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(isSelected ? [.isButton, .isSelected] : .isButton)
        .accessibilityAction(.default, action)
    }
}

struct SearchButton: View {
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            let shape = RoundedRectangle(cornerRadius: Radius.control, style: .continuous)
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass").font(.system(size: 13)).frame(width: 18)
                Text("Search")
                Spacer(minLength: 8)
                Text("⌘K").font(.caption.weight(.medium)).foregroundStyle(.tertiary)
            }
            .foregroundStyle(Ink.tertiary)
            .padding(.horizontal, 8)
            .frame(maxWidth: .infinity, minHeight: 28)
            .background(shape.fill(Color(white: 0.5, opacity: 0.14)))
            .contentShape(shape)
        }
        .buttonStyle(.plain)
        .focusEffectDisabled()
        .help("Search items and run commands (⌘K)")
    }
}

/// Shows or hides the sidebar (⌃⌘S; ⌘S is Save everywhere on the Mac).
struct SidebarToggle: View {
    let model: TodayModel

    var body: some View {
        IconButton("sidebar.left", help: model.shell.isSidebarVisible ? "Hide Sidebar (⌃⌘S)" : "Show Sidebar (⌃⌘S)") {
            model.toggleSidebar()
        }
    }
}

extension TodayModel {
    func toggleSidebar() {
        withAnimation(.snappy(duration: 0.28)) { shell.isSidebarVisible.toggle() }
    }

    /// The next or previous space, with every space first.
    func showAdjacentSpace(_ offset: Int) {
        let keys: [String?] = [nil] + shell.spaces.map(\.key)
        let index = keys.firstIndex(of: shell.spaceKey) ?? 0
        let next = (index + offset + keys.count) % keys.count
        withAnimation(.snappy) { shell.spaceKey = keys[next] }
    }
}

