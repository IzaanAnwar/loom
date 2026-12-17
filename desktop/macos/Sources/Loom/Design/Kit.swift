import AppKit
import SwiftUI

extension EnvironmentValues {
    /// Set by the window: whether the page's bar holds the sidebar button, and room for the traffic lights before it.
    @Entry var barLead = BarLead()
}

struct BarLead: Equatable {
    var showsSidebarButton = false
    var trafficLights: CGFloat = 0
    var toggleSidebar: @MainActor () -> Void = {}

    static func == (a: BarLead, b: BarLead) -> Bool {
        a.showsSidebarButton == b.showsSidebarButton && a.trafficLights == b.trafficLights
    }
}

/// Every page's frame: its bar (title, a quiet subtitle, the page's own controls on the right), then the page. Empty
/// room in the bar drags the window. A view deep in the page adds its own controls to the bar with `.barTools`.
struct PageFrame<Trailing: View, Content: View>: View {
    let title: String
    var subtitle: String?
    @ViewBuilder var trailing: () -> Trailing
    @ViewBuilder var content: () -> Content

    var body: some View {
        content()
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .safeAreaInset(edge: .top, spacing: 0) { Color.clear.frame(height: 52) }
            .overlayPreferenceValue(BarToolsKey.self, alignment: .top) { tools in
                PageBar(title: title, subtitle: subtitle) {
                    HStack(spacing: 8) {
                        ForEach(tools) { tool in tool.view }
                        trailing()
                    }
                }
            }
    }
}

extension PageFrame where Trailing == EmptyView {
    init(title: String, subtitle: String? = nil, @ViewBuilder content: @escaping () -> Content) {
        self.init(title: title, subtitle: subtitle, trailing: { EmptyView() }, content: content)
    }
}

struct BarTool: Identifiable {
    let id: String
    let view: AnyView
}

struct BarToolsKey: PreferenceKey {
    static let defaultValue: [BarTool] = []
    static func reduce(value: inout [BarTool], nextValue: () -> [BarTool]) { value += nextValue() }
}

extension View {
    /// Puts controls in the page's bar, left of the page's own, for as long as this view shows.
    func barTools<Tools: View>(_ id: String = #fileID + "\(#line)", @ViewBuilder _ tools: () -> Tools) -> some View {
        preference(key: BarToolsKey.self, value: [BarTool(id: id, view: AnyView(tools()))])
    }
}

struct PageBar<Trailing: View>: View {
    let title: String
    var subtitle: String?
    @ViewBuilder var trailing: () -> Trailing
    @Environment(\.barLead) private var lead

    var body: some View {
        HStack(spacing: 6) {
            if lead.showsSidebarButton {
                Color.clear.frame(width: lead.trafficLights, height: 1)
                IconButton("sidebar.left", help: "Show the sidebar (⌃⌘S)", action: lead.toggleSidebar)
                    .padding(.leading, -8)
                    .padding(.trailing, 4)
            }
            Text(title)
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(Ink.label)
                .lineLimit(1)
                .accessibilityAddTraits(.isHeader)
            if let subtitle, !subtitle.isEmpty {
                Text(subtitle)
                    .font(.system(size: 13))
                    .foregroundStyle(Ink.tertiary)
                    .lineLimit(1)
                    .padding(.leading, 6)
                    .contentTransition(.numericText())
            }
            Spacer(minLength: 12)
            trailing()
        }
        .padding(.leading, 22)
        .padding(.trailing, 14)
        .frame(height: 52)
        .background(WindowDragArea())
        .background(Ink.window)
    }
}

extension View {
    /// A page's reading column: centred, at most `width` wide, with the page's margins.
    func pageColumn(_ width: CGFloat = 760) -> some View {
        padding(.horizontal, 10)
            .padding(.top, 22)
            .padding(.bottom, 60)
            .frame(maxWidth: width, alignment: .leading)
            .frame(maxWidth: .infinity)
            .padding(.horizontal, 12)
    }
}

/// A page's one headline and the line under it.
struct PageHeadline: View {
    let title: String
    var lead: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(title)
                .displayStyle()
                .foregroundStyle(Ink.label)
                .contentTransition(.numericText())
                .accessibilityAddTraits(.isHeader)
            if let lead {
                Text(lead).font(TextStyle.body).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.bottom, 22)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// A small grey label over a section: "Being worked on".
struct SectionLabel: View {
    let title: String
    var top: CGFloat = 24

    init(_ title: String, top: CGFloat = 24) {
        self.title = title
        self.top = top
    }

    var body: some View {
        Text(title)
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle(Ink.tertiary)
            .padding(.horizontal, 10)
            .padding(.top, top)
            .padding(.bottom, 6)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityAddTraits(.isHeader)
    }
}

/// A group's heading that folds it: a turning chevron, the title and its count.
struct FoldHead: View {
    let title: String
    let count: Int
    let isOpen: Bool
    let toggle: () -> Void

    var body: some View {
        Button(action: toggle) {
            HStack(spacing: 8) {
                Image(systemName: "chevron.right")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(Ink.tertiary)
                    .rotationEffect(.degrees(isOpen ? 90 : 0))
                Text(title).foregroundStyle(Ink.secondary)
                Text("\(count)").fontWeight(.regular).foregroundStyle(Ink.tertiary).monospacedDigit()
                    .contentTransition(.numericText())
                Spacer(minLength: 0)
            }
            .font(.system(size: 13, weight: .medium))
            .padding(.horizontal, 12)
            .frame(height: 36)
            .contentShape(Rectangle())
        }
        .buttonStyle(.row())
        .accessibilityLabel("\(title), \(count)")
        .accessibilityValue(isOpen ? "open" : "folded")
        .accessibilityHint(isOpen ? "Folds the group" : "Opens the group")
    }
}

/// Nothing to show here: what this place is, and the one thing to do next.
struct EmptyState<Actions: View>: View {
    let symbol: String
    let title: String
    var detail: String?
    @ViewBuilder var actions: () -> Actions

    var body: some View {
        VStack(spacing: 8) {
            Image(systemName: symbol)
                .font(.system(size: 26, weight: .light))
                .foregroundStyle(Ink.tertiary)
                .padding(.bottom, 4)
                .accessibilityHidden(true)
            Text(title).font(.system(size: 15, weight: .semibold)).foregroundStyle(Ink.label)
            if let detail {
                Text(detail)
                    .font(TextStyle.body)
                    .foregroundStyle(Ink.secondary)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 360)
                    .fixedSize(horizontal: false, vertical: true)
            }
            actions().padding(.top, 8)
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .accessibilityElement(children: .contain)
    }
}

extension EmptyState where Actions == EmptyView {
    init(symbol: String, title: String, detail: String? = nil) {
        self.init(symbol: symbol, title: title, detail: detail) { EmptyView() }
    }
}

/// A read that failed: what failed, the reason loom gave, and Try Again.
struct ErrorState: View {
    let title: String
    let reason: String
    var retry: (() async -> Void)?

    var body: some View {
        EmptyState(symbol: "exclamationmark.triangle", title: title, detail: reason) {
            if let retry { ActionButton("Try Again", action: retry).buttonStyle(.secondary) }
        }
    }
}

/// Long text shown to `lines` lines with a soft fade, then "Show more"; the rest unfolds in place. Only the opening
/// is laid out while it is folded, so a 15,000-character ask costs no more than a short one.
struct ClampedText: View {
    let text: String
    var lines: CGFloat = 4
    @State private var shown: CGFloat = 0
    @State private var isOpen = false

    init(_ text: String, lines: CGFloat = 4) {
        self.text = text
        self.lines = lines
    }

    private var limit: CGFloat { lines * 18.5 }
    /// Enough of the text to fill the folded lines several times over, cut at a line's end.
    private var opening: String {
        guard text.count > 900 else { return text }
        let cut = text.prefix(900)
        return String(cut.range(of: "\n", options: .backwards).map { cut[..<$0.lowerBound] } ?? cut)
    }
    private var isLong: Bool { opening.count < text.count || shown > limit + 4 }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            MarkdownText(isOpen ? text : opening)
                .fixedSize(horizontal: false, vertical: true)
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { if !isOpen { shown = $0 } }
                .frame(maxHeight: isLong && !isOpen ? limit : nil, alignment: .top)
                .clipped()
                .mask {
                    VStack(spacing: 0) {
                        Rectangle()
                        if isLong && !isOpen {
                            LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom).frame(height: 18)
                        }
                    }
                }
            if isLong {
                Button(isOpen ? "Show less" : "Show more") { withMotion(Motion.fold) { isOpen.toggle() } }
                    .buttonStyle(.quietLink)
                    .font(.system(size: 12, weight: .medium))
                    .accessibilityHint(isOpen ? "Shows the first lines only" : "Shows the whole text")
            }
        }
    }
}

/// A row of choices with a thumb that slides to the picked one.
struct Segments<Value: Hashable>: View {
    @Binding var selection: Value
    let options: [(value: Value, title: String)]
    @Namespace private var thumb

    var body: some View {
        HStack(spacing: 0) {
            ForEach(options, id: \.value) { option in
                let isOn = option.value == selection
                Button {
                    withMotion(Motion.thumb) { selection = option.value }
                } label: {
                    Text(option.title)
                        .font(.system(size: 13, weight: isOn ? .medium : .regular))
                        .foregroundStyle(isOn ? Ink.label : Ink.secondary)
                        .padding(.horizontal, 12)
                        .frame(height: 26)
                        .background {
                            if isOn {
                                RoundedRectangle(cornerRadius: 6, style: .continuous)
                                    .fill(Ink.thumb)
                                    .shadow(color: .black.opacity(0.16), radius: 1, y: 1)
                                    .matchedGeometryEffect(id: "thumb", in: thumb)
                            }
                        }
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(isOn ? [.isSelected] : [])
            }
        }
        .padding(2)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Ink.fill))
        .fixedSize()
        .accessibilityElement(children: .contain)
    }
}

/// A menu in a page's bar, drawn as a quiet button: the repo filter, Group.
struct BarMenu<Content: View>: View {
    let title: String
    let symbol: String
    var help: String = ""
    @ViewBuilder var content: () -> Content

    var body: some View {
        Menu(content: content) {
            Label(title, systemImage: symbol).labelStyle(.titleAndIcon)
        }
        .menuStyle(.button)
        .buttonStyle(.secondary)
        .menuIndicator(.hidden)
        .fixedSize()
        .help(help)
    }
}
