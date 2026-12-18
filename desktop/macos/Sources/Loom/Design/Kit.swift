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
/// The page comes up under a bar that stays put: the old page is gone at once and the new one rises from 40%. Content
/// fades out over 12 pt where it meets the bar, and once a scroll view marked `.pageScroll()` has moved, the bar shows a
/// hairline.
struct PageFrame<Trailing: View, Content: View>: View {
    let title: String
    var subtitle: String?
    @ViewBuilder var trailing: () -> Trailing
    @ViewBuilder var content: () -> Content
    @State private var scrolled = false
    @State private var shown = false
    @Environment(\.animatesPageEntrance) private var animates

    var body: some View {
        content()
            .environment(\.pageScrolled, $scrolled)
            .modifier(Rising(progress: shown || !animates ? 1 : 0))
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .mask(alignment: .top) {
                VStack(spacing: 0) {
                    LinearGradient(colors: [.clear, .black], startPoint: .top, endPoint: .bottom).frame(height: 12)
                    Rectangle()
                }
            }
            .safeAreaInset(edge: .top, spacing: 0) { Color.clear.frame(height: 52) }
            .overlayPreferenceValue(BarToolsKey.self, alignment: .top) { tools in
                PageBar(title: title, subtitle: subtitle, scrolled: scrolled) {
                    HStack(spacing: 8) {
                        ForEach(tools) { tool in tool.view }
                        trailing()
                    }
                }
            }
            .onAppear { if animates { withMotion(Motion.page) { shown = true } } }
    }
}

extension EnvironmentValues {
    /// Whether a page that appears now rises into place: not the first page the window shows.
    @Entry var animatesPageEntrance = false
    /// Set by a page's scroll view: whether it has moved from the top.
    @Entry var pageScrolled: Binding<Bool> = .constant(false)
}

extension View {
    /// Marks a page's main scroll view: once it moves from the top, the page's bar shows a hairline.
    func pageScroll() -> some View { modifier(PageScroll()) }
}

private struct PageScroll: ViewModifier {
    @Environment(\.pageScrolled) private var scrolled

    func body(content: Content) -> some View {
        content.onScrollGeometryChange(for: Bool.self) { $0.contentOffset.y + $0.contentInsets.top > 0.5 } action: { _, moved in
            if scrolled.wrappedValue != moved { scrolled.wrappedValue = moved }
        }
    }
}

/// A page's content coming up: from 40% and 5 pt low to full and in place. Reduce Motion: no rise.
struct Rising: ViewModifier {
    let progress: Double
    @Environment(\.accessibilityReduceMotion) private var reduce

    func body(content: Content) -> some View {
        content
            .opacity(0.4 + 0.6 * progress)
            .offset(y: reduce ? 0 : 5 * (1 - progress))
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
    var scrolled = false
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
        .overlay(alignment: .bottom) {
            Rectangle().fill(Ink.line).frame(height: 1).opacity(scrolled ? 1 : 0).motion(Motion.hover, value: scrolled)
        }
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

/// Long text folded to its first paragraph, at most `lines` lines tall with the last line fading out, then "Show
/// More". Opening it runs in two steps: the next stretch unfolds with motion, then the rest of a very long text is laid
/// out without any, so a 15,000-character ask costs no more than a short one and the motion never waits for it.
struct ClampedText: View {
    let text: String
    var lines: Int = 4
    private enum Depth { case folded, opening, all }
    @State private var depth = Depth.folded
    @State private var truncated = false
    @State private var unfolding: Task<Void, Never>?

    init(_ text: String, lines: Int = 4) {
        self.text = text
        self.lines = lines
    }

    private var paragraphs: [String] { text.components(separatedBy: "\n\n").map(\.trimmed).filter { !$0.isEmpty } }
    private var first: String { paragraphs.first ?? text }
    /// Enough of the text to fill a screen, cut at a line's end.
    private var opening: String {
        guard text.count > 900 else { return text }
        let cut = text.prefix(900)
        return String(cut.range(of: "\n", options: .backwards).map { cut[..<$0.lowerBound] } ?? cut)
    }
    private var isLong: Bool { paragraphs.count > 1 || truncated }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            switch depth {
            case .folded:
                Text(Self.inline(first))
                    .lineLimit(lines)
                    .fixedSize(horizontal: false, vertical: true)
                    .background {
                        // The paragraph unclamped, measured against the clamped one: is anything hidden?
                        Text(Self.inline(first)).fixedSize(horizontal: false, vertical: true).hidden()
                            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { full in truncated = full > lineHeight * CGFloat(lines) + 2 }
                    }
                    .mask {
                        VStack(spacing: 0) {
                            Rectangle()
                            if isLong { LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom).frame(height: 18) }
                        }
                    }
                    .textSelection(.enabled)
            case .opening: MarkdownText(opening).transition(.reducible(.opacity))
            case .all: MarkdownText(text)
            }
            if isLong {
                Button(depth == .folded ? "Show More" : "Show Less", action: toggle)
                    .buttonStyle(.quietLink)
                    .font(.system(size: 12, weight: .medium))
                    .accessibilityHint(depth == .folded ? "Shows the whole text" : "Shows the first lines only")
            }
        }
        .clipped()
    }

    private var lineHeight: CGFloat { 16 }

    private func toggle() {
        unfolding?.cancel()
        guard depth == .folded else {
            withMotion(Motion.fold) { depth = .folded }
            return
        }
        withMotion(Motion.fold) { depth = .opening }
        guard opening.count < text.count else { return }
        unfolding = Task {
            try? await Task.sleep(for: .milliseconds(320))
            guard !Task.isCancelled else { return }
            depth = .all
        }
    }

    /// A paragraph's inline markdown (bold, code, links) as styled text.
    static func inline(_ text: String) -> AttributedString {
        (try? AttributedString(markdown: text, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace))) ?? AttributedString(text)
    }
}

/// A row of choices with a thumb that slides to the picked one. The thumb moves in the click's own frame; what the
/// choice shows is built on the next pass, so a heavy view never holds the thumb back.
struct Segments<Value: Hashable>: View {
    @Binding var selection: Value
    let options: [(value: Value, title: String)]
    @Namespace private var thumb
    @State private var picked: Value?

    var body: some View {
        let current = picked ?? selection
        HStack(spacing: 0) {
            ForEach(options, id: \.value) { option in
                let isOn = option.value == current
                Button {
                    withMotion(Motion.thumb) { picked = option.value }
                    afterThisFrame { selection = option.value }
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
        .onChange(of: selection) { _, value in if picked != value { picked = nil } }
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
