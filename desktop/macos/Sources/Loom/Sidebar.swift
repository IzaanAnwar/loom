// Sidebar adapted from OpenBoard's SidebarView.swift and SpaceBar.swift (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

enum Sidebar {
    static let defaultWidth = 230.0
    static let widths = 190.0...320.0
    /// Room for the window's close, minimize and zoom buttons at the top left.
    static let trafficLightsWidth = 78.0
    static let titleBarRowHeight = 38.0
}

/// The sidebar: search, then the pages by section (boards, workspace, the team's pages), the labels of the board,
/// and along the bottom the spaces. A space narrows every board and page to its repo and gives the window its theme.
struct SidebarView: View {
    let model: TodayModel
    @AppStorage(SettingKey.themeTint) private var tint: ThemeTint = .off
    @Environment(\.colorScheme) private var systemScheme

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            header
            ScrollView {
                VStack(alignment: .leading, spacing: 1) {
                    ForEach(Destination.Section.allCases) { section in
                        let pages = Destination.pages(in: section)
                        if !pages.isEmpty {
                            SectionTitle(title: section.rawValue)
                            ForEach(pages) { page in
                                SidebarRow(
                                    title: page.title, symbol: page.symbol, detail: detail(for: page),
                                    isLocked: page == .today && model.snapshot?.hidden != nil,
                                    isSelected: model.page == page
                                ) { model.page = page }
                            }
                        }
                    }
                    let labels = model.allLabels
                    if !labels.isEmpty {
                        SectionTitle(title: "Labels")
                        ForEach(labels.prefix(12), id: \.self) { label in
                            SidebarRow(
                                title: label, symbol: "circle.fill", tint: Palette.color(named: label),
                                isSelected: model.shell.labelFilter == [label] && model.page == .shared
                            ) {
                                model.shell.clearFilters()
                                model.shell.labelFilter = [label]
                                model.page = .shared
                            }
                        }
                    }
                }
                .padding(.horizontal, 10)
                .padding(.bottom, 12)
            }
            .scrollIndicators(.never)
            SpaceBar(model: model)
        }
        .environment(\.colorScheme, model.spaceScheme(tint: tint) ?? systemScheme)
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                Color.clear.frame(width: Sidebar.trafficLightsWidth - 16)
                SidebarToggle(model: model)
                Spacer()
            }
            .frame(height: Sidebar.titleBarRowHeight)
            .contentShape(Rectangle())
            .gesture(WindowDragGesture())
            SearchButton { model.search = true }
                .padding(.horizontal, -6)
        }
        .padding(.horizontal, 16)
        .padding(.bottom, 8)
    }

    private func detail(for page: Destination) -> String? {
        switch page {
        case .today:
            guard let count = model.snapshot.map(\.needsYouCount), count > 0 else { return nil }
            return "\(count)"
        case .shared:
            let count = model.sharedItems.filter { !$0.isArchived && $0.ended == nil && model.shell.inSpace($0) }.count
            return count > 0 ? "\(count)" : nil
        case .archive:
            let count = model.sharedItems.filter(\.isArchived).count
            return count > 0 ? "\(count)" : nil
        default:
            return nil
        }
    }
}

private struct SectionTitle: View {
    let title: String

    var body: some View {
        Text(title)
            .font(.caption.weight(.semibold))
            .foregroundStyle(.secondary)
            .padding(.horizontal, 8)
            .padding(.top, 12)
            .padding(.bottom, 4)
    }
}

/// A sidebar line with an icon, a title and an optional count. The open one sits on a grey fill, its icon in the
/// accent.
struct SidebarRow: View {
    let title: String
    let symbol: String
    var detail: String?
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
            } else if let detail {
                Text(detail).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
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

/// The bar along the bottom: every space at once, then one icon per space. A click switches the space; a
/// right-click edits its theme.
private struct SpaceBar: View {
    let model: TodayModel

    var body: some View {
        HStack(spacing: 2) {
            SpaceIcon(model: model, space: nil)
            ForEach(model.shell.spaces) { space in
                SpaceIcon(model: model, space: space)
            }
        }
        .padding(3)
        .liquidGlass(in: Capsule())
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
    }
}

private struct SpaceIcon: View {
    let model: TodayModel
    let space: Space?
    @State private var isHovered = false

    private var isCurrent: Bool { model.shell.spaceKey == space?.key }

    private var isEditing: Binding<Bool> {
        Binding(
            get: { space != nil && model.shell.editingThemeKey == space?.key },
            set: { if !$0 { model.shell.editingThemeKey = nil } }
        )
    }

    var body: some View {
        let style = model.shell.style(of: space?.key)
        let color = style.flatMap { $0.colors.first }.flatMap(HSB.init(hex:))?.color ?? .secondary
        Button {
            withAnimation(.snappy) { model.shell.spaceKey = space?.key }
        } label: {
            Group {
                if let space {
                    if let icon = style?.icon, !icon.isEmpty, isCurrent || isHovered {
                        Image(systemName: icon).font(.system(size: 11, weight: .semibold)).foregroundStyle(color)
                    } else if isCurrent || isHovered {
                        Text(String(space.name.prefix(1)).uppercased()).font(.system(size: 12, weight: .bold)).foregroundStyle(color)
                    } else {
                        Circle().fill(color.opacity(0.8)).frame(width: 7, height: 7)
                    }
                } else {
                    Image(systemName: "square.grid.2x2").font(.system(size: 11, weight: .semibold))
                }
            }
            .frame(width: 26, height: 26)
            .background(Circle().fill(isCurrent ? Color.primary.opacity(0.12) : .clear))
            .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .focusEffectDisabled()
        .onHover { isHovered = $0 }
        .help(space.map { "\($0.name) (\($0.repo))" } ?? "Every space")
        .contextMenu {
            if let space {
                Button("Edit Theme…") { model.shell.editingThemeKey = space.key }
                Button("Reset Theme") { model.shell.saveStyle(.standard(for: space.key), for: space.key) }
            }
        }
        .popover(isPresented: isEditing, arrowEdge: .top) {
            if let space { ThemeEditor(model: model, key: space.key) }
        }
    }
}
