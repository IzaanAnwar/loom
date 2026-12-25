import AppKit
import SwiftUI

extension EnvironmentValues {
    /// Set by the window: the room at the start of the page's bar that the window's own controls cover while the
    /// sidebar is hidden.
    @Entry var barLead: CGFloat = 0
}

/// Every page's frame: its bar (title, a quiet subtitle, the page's own controls on the right), then the page. Empty
/// room in the bar drags the window. A view deep in the page adds its own controls to the bar with `.barTools`.
/// The page comes up under a bar that stays put: the old page is gone at once and the new one rises 5 pt. Content
/// fades out over 12 pt where it meets the bar, and once a scroll view marked `.pageScroll()` has moved, the bar shows a
/// hairline. VoiceOver reads the bar first, though it is drawn over the page.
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
            .safeAreaInset(edge: .top, spacing: 0) { Color.clear.frame(height: Metrics.bar) }
            .fadesUnderBar()
            .overlayPreferenceValue(BarToolsKey.self, alignment: .top) { tools in
                PageBar(title: title, subtitle: subtitle, scrolled: scrolled) {
                    HStack(spacing: 8) {
                        ForEach(tools) { tool in tool.view }
                        trailing()
                    }
                }
                .accessibilitySortPriority(1)
            }
            .accessibilityElement(children: .contain)
            .onAppear {
                if animates { withMotion(Motion.page) { shown = true } } else { shown = true }
            }
    }
}

extension PageFrame where Trailing == EmptyView {
    init(title: String, subtitle: String? = nil, @ViewBuilder content: @escaping () -> Content) {
        self.init(title: title, subtitle: subtitle, trailing: { EmptyView() }, content: content)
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

/// A page's content coming up: 5 pt low to in place. It is always fully drawn: an animation that never runs to its
/// end, in a window that is not being drawn, can leave it 5 pt low but never faded. Reduce Motion: no rise.
struct Rising: ViewModifier {
    let progress: Double
    @Environment(\.accessibilityReduceMotion) private var reduce

    // Drawn moved, never laid out moved: a scroll view under it keeps its offset at the top, so the bar's line under
    // it does not show for a page that has not scrolled.
    func body(content: Content) -> some View {
        let rise = reduce ? 0 : 5 * (1 - progress)
        return content.visualEffect { effect, _ in effect.offset(y: rise) }
    }
}

nonisolated struct BarTool: Identifiable {
    let id: String
    let view: AnyView
}

nonisolated struct BarToolsKey: PreferenceKey {
    /// Made fresh on each read: the views it holds belong to whichever page reads them.
    static var defaultValue: [BarTool] { [] }
    static func reduce(value: inout [BarTool], nextValue: () -> [BarTool]) { value += nextValue() }
}

extension View {
    /// Puts controls in the page's bar, left of the page's own, for as long as this view shows. `id` names them: two
    /// views that put tools in the bar at once need two names.
    func barTools<Tools: View>(_ id: String, @ViewBuilder _ tools: () -> Tools) -> some View {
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
            if lead > 0 { Color.clear.frame(width: lead, height: 1) }
            // New words replace the old ones whole: letters of two titles never blend. A count that changes in the same
            // words still rolls to its new number. A page whose headline names it leaves the bar empty.
            if !title.isEmpty {
                Text(title)
                    .font(TextStyle.barTitle)
                    .foregroundStyle(Ink.label)
                    .lineLimit(1)
                    .contentTransition(.identity)
                    .accessibilityAddTraits(.isHeader)
            }
            if let subtitle, !subtitle.isEmpty {
                // Where the whole line has no room, only its first clause: a count is never cut in half.
                ViewThatFits(in: .horizontal) {
                    Text(subtitle)
                    Text(subtitle.components(separatedBy: " · ")[0])
                    Text("")
                }
                .font(TextStyle.body)
                .foregroundStyle(Ink.quiet)
                .lineLimit(1)
                .padding(.leading, 6)
                .contentTransition(.numericText())
                .id(subtitle.filter { !$0.isNumber })
                .transition(.identity)
            }
            Spacer(minLength: 12)
            trailing()
        }
        .padding(.leading, Metrics.barInset)
        .padding(.trailing, 14)
        .frame(height: Metrics.bar)
        .background(WindowDragArea())
        .background(Ink.window)
        .overlay(alignment: .bottom) {
            Rectangle().fill(Ink.line).frame(height: 1).opacity(scrolled ? 1 : 0).motion(Motion.hover, value: scrolled)
        }
    }
}

extension View {
    /// The list a page keeps on its left, with a hairline between it and what it opens.
    func listPane() -> some View {
        frame(width: Metrics.listPane)
            .overlay(alignment: .trailing) { Rectangle().fill(Ink.line).frame(width: 1) }
    }

    /// A page's reading column: centred, at most `width` wide, with the page's margins.
    func pageColumn(_ width: CGFloat = Metrics.column) -> some View {
        padding(.top, 22)
            .padding(.bottom, 60)
            .pageColumnWidth(width)
    }

    /// The page column's sides alone: for what sits under or over a page's column and must line up with it, as the
    /// message field under a conversation does.
    func pageColumnWidth(_ width: CGFloat = Metrics.column) -> some View {
        padding(.horizontal, 10)
            .frame(maxWidth: width, alignment: .leading)
            .frame(maxWidth: .infinity)
            .padding(.horizontal, 12)
    }
}

/// A page's one headline and the line under it; `stakes` ends that line in the waits orange, for what holds work back.
struct PageHeadline: View {
    let title: String
    var lead: String?
    var stakes: String?
    var titleInk = AnyShapeStyle(Ink.label)
    /// At most this many lines, the rest cut at the end: for a headline made of a name someone else wrote.
    var lines: Int?

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title)
                .displayStyle()
                .foregroundStyle(titleInk)
                .lineLimit(lines)
                .truncationMode(.tail)
                .contentTransition(.numericText())
                .accessibilityAddTraits(.isHeader)
            if lead != nil || stakes != nil {
                let tail = stakes.map { Text((lead == nil ? "" : " · ") + $0).foregroundStyle(Ink.ask) } ?? Text(verbatim: "")
                Text("\(Text(lead ?? ""))\(tail)").font(TextStyle.body).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.bottom, 22)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
