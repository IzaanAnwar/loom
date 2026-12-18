import SwiftUI

/// The type scale: SF Pro at the preview's sizes. Body 400, what is read first 510, headings 590. Nothing below 11 pt.
enum TextStyle {
    static let display = Font.system(size: 22, weight: .semibold)
    static let title = Font.system(size: 15, weight: .semibold)
    static let headline = Font.system(size: 13, weight: .semibold)
    static let body = Font.system(size: 13)
    static let callout = Font.system(size: 12)
    static let caption = Font.system(size: 11, weight: .medium)
    static let mono = Font.system(size: 11, weight: .medium, design: .monospaced)
}

/// Corner radii, continuous: chips, icon buttons, rows and buttons, cards, open groups, floating sheets.
enum Radius {
    static let chip: CGFloat = 5
    static let control: CGFloat = 7
    static let row: CGFloat = 8
    static let card: CGFloat = 9
    static let group: CGFloat = 12
    static let sheet: CGFloat = 14
}

/// The window's fixed measures, in points.
enum Metrics {
    /// The bar across the top of every column; the traffic lights are centred in it.
    static let bar: CGFloat = 52
    /// How far content fades as it meets a bar.
    static let barFade: CGFloat = 12
    static let sidebar = 236.0
    static let sidebarRange = 200.0...320.0
    static let panel = 372.0
    static let panelRange = 320.0...560.0
    /// The narrowest a page may get beside the sidebar and the panel; below it the panel floats over the page.
    static let narrowestPage: CGFloat = 420
    /// A reading page's column, and the Work list's.
    static let column: CGFloat = 760
    static let wideColumn: CGFloat = 1080
}

extension View {
    /// Puts `header` in a bar-high strip at the top, above a scroll view that scrolls under it. An inset, not a row
    /// above the scroll view: a scroll view reaches up under the title bar and would take the header's clicks.
    func pinnedHeader<Header: View>(@ViewBuilder _ header: () -> Header) -> some View {
        safeAreaInset(edge: .top, spacing: 0) { Color.clear.frame(height: Metrics.bar) }
            .fadesUnderBar()
            .overlay(alignment: .top) { header().frame(height: Metrics.bar) }
    }

    /// Content that scrolls up to a bar fades out over the 12 pt below it and never shows under it. A scroll view
    /// reaches up under the bar, so the fade is placed from the top of the whole area, past the bar's height.
    func fadesUnderBar() -> some View {
        mask(alignment: .top) {
            VStack(spacing: 0) {
                Color.clear.frame(height: Metrics.bar)
                LinearGradient(colors: [.clear, .black], startPoint: .top, endPoint: .bottom).frame(height: Metrics.barFade)
                Rectangle()
            }
        }
    }
}
