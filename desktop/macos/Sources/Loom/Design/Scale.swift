import SwiftUI

/// The type scale: SF Pro at the preview's sizes. Body 400, what is read first 510, headings 590. Nothing below 11 pt.
nonisolated enum TextStyle {
    static let display = Font.system(size: 22, weight: .semibold)
    /// An item's or a pane's name over its page.
    static let heading = Font.system(size: 17, weight: .semibold)
    static let title = Font.system(size: 15, weight: .semibold)
    /// What is typed into search.
    static let field = Font.system(size: 15)
    /// A page's name in its bar.
    static let barTitle = Font.system(size: 14, weight: .semibold)
    static let headline = Font.system(size: 13, weight: .semibold)
    /// A row's name, a button, the picked choice: read first in a line.
    static let rowTitle = Font.system(size: 13, weight: .medium)
    static let body = Font.system(size: 13)
    static let callout = Font.system(size: 12)
    /// A small grey label over a group: "Description", "Repositories".
    static let label = Font.system(size: 12, weight: .medium)
    /// The second line under a row's name.
    static let detail = Font.system(size: 11.5)
    static let caption = Font.system(size: 11, weight: .medium)
    /// A hint under a field.
    static let footnote = Font.system(size: 11)
    /// The kind of a card above its words: "Question", "Merge".
    static let eyebrow = Font.system(size: 11, weight: .semibold)
    /// An item's or a pull request's name, "ITEM-868" or "#728": a name, not code, so in the text face with even digits.
    static let itemID = Font.system(size: 11, weight: .medium).monospacedDigit()
    /// A branch, a tag or a file: code, in the code face.
    static let mono = Font.system(size: 11, weight: .medium, design: .monospaced)
    /// A command or a block of code.
    static let code = Font.system(size: 12, design: .monospaced)
    /// A code to type somewhere else, large enough to read across a room.
    static let codeDisplay = Font.system(size: 22, weight: .semibold, design: .monospaced)
}

/// SF Symbols beside text, by the job they do: one size and weight per job everywhere.
nonisolated enum Glyph {
    /// A pop-up's up-down chevron.
    static let popUp = Font.system(size: 8, weight: .semibold)
    /// A group's turning chevron.
    static let fold = Font.system(size: 10, weight: .semibold)
    /// A lock beside a name.
    static let lock = Font.system(size: 10)
    /// A row's trailing chevron.
    static let disclosure = Font.system(size: 11, weight: .semibold)
    /// A fact's tick or cross.
    static let fact = Font.system(size: 12)
    /// The mark that leads a row in search.
    static let row = Font.system(size: 13)
    /// A banner's warning.
    static let banner = Font.system(size: 13, weight: .semibold)
    /// A place in the sidebar, an icon button, an item's status ring.
    static let place = Font.system(size: 14)
    /// A pane in Settings.
    static let pane = Font.system(size: 15)
    /// A session never named, in place of its avatar.
    static let session = Font.system(size: 16)
    /// The mark on a card that stands for something kept from you.
    static let notice = Font.system(size: 15, weight: .semibold)
    /// An empty page's picture.
    static let empty = Font.system(size: 26, weight: .light)
    /// A timeline entry's mark inside its 18 pt disc; a plain entry is a small dot.
    static let entry = Font.system(size: 8, weight: .bold)
    static let entryDot = Font.system(size: 4, weight: .bold)

    /// An avatar's letters: half the avatar.
    static func avatar(_ size: CGFloat) -> Font { .system(size: size * 0.5, weight: .semibold) }
    /// The send arrow, a little under half its button.
    static func send(_ size: CGFloat) -> Font { .system(size: (size * 0.46).rounded(), weight: .bold) }
}

/// Corner radii, continuous: chips, icon buttons, rows and buttons, cards, open groups, floating sheets.
nonisolated enum Radius {
    static let chip: CGFloat = 5
    static let control: CGFloat = 7
    static let row: CGFloat = 8
    static let card: CGFloat = 9
    static let group: CGFloat = 12
    static let sheet: CGFloat = 14
}

/// How far a surface stands off the page, as its shadow: one scale, so things at the same height cast the same shadow.
nonisolated struct Elevation: Equatable {
    let opacity: Double
    let radius: CGFloat
    let y: CGFloat

    static let none = Elevation(opacity: 0, radius: 0, y: 0)
    /// A resting card's edge.
    static let edge = Elevation(opacity: 0.05, radius: 1, y: 1)
    /// The picked choice's thumb in a segmented control.
    static let thumb = Elevation(opacity: 0.16, radius: 1, y: 1)
    /// A card under the pointer, a message, a small control over the page.
    static let raised = Elevation(opacity: 0.10, radius: 5, y: 2)
    /// What is being typed into, or dragged.
    static let lifted = Elevation(opacity: 0.12, radius: 12, y: 4)
    /// What floats over the window: search, a note, a panel over the page.
    static let floating = Elevation(opacity: 0.18, radius: 22, y: 10)
    /// Search over the whole window: it stands well off the page, so the page behind needs no dimming.
    static let spotlight = Elevation(opacity: 0.22, radius: 32, y: 24)
}

extension View {
    func elevation(_ level: Elevation) -> some View {
        shadow(color: .black.opacity(level.opacity), radius: level.radius, y: level.y)
    }
}

/// The window's fixed measures, in points.
nonisolated enum Metrics {
    /// The bar across the top of every column; the traffic lights are centred in it.
    static let bar: CGFloat = 52
    /// How far content fades as it meets a bar.
    static let barFade: CGFloat = 12
    /// Where a page's bar starts its title.
    static let barInset = 22.0
    static let sidebar = 236.0
    static let sidebarRange = 200.0...320.0
    static let panel = 372.0
    static let panelRange = 320.0...560.0
    /// The narrowest a page may get beside the sidebar and the panel; below it the panel floats over the page.
    static let narrowestPage: CGFloat = 420
    /// A reading page's column, and the Work list's.
    static let column: CGFloat = 760
    /// The column beside a page's own at wide sizes, and the gap before it.
    static let sideColumn: CGFloat = 340
    static let sideGap: CGFloat = 40
    /// How far a side column starts below the main one's top: level with the first line under the headline.
    static let sideColumnTop: CGFloat = 58
    /// What `pageColumn` adds on both sides of its width.
    static let pageColumnMargins: CGFloat = 44
    /// The window width below which an open panel takes the sidebar's room.
    static let roomForSidebarAndPanel: CGFloat = 1100
    static let wideColumn: CGFloat = 1080
    /// A board column: wide enough for two lines of a name, never so wide its cards turn into bands.
    static let boardColumn: ClosedRange<CGFloat> = 260...340
    /// The list a page keeps beside what it opens: Docs' files, Room's conversations.
    static let listPane: CGFloat = 264
    /// A sheet's width: one form, read top to bottom.
    static let sheet: CGFloat = 460
    /// A popover's text and fields: a short note or a reason, a few lines at most.
    static let popover: CGFloat = 280
    /// The command palette, and how tall its list grows before it scrolls.
    static let palette: CGFloat = 600
    static let paletteList: CGFloat = 420
    /// A search hit read in full: a conversation's moment or a document's section.
    static let previewHeight: CGFloat = 520
}

extension View {
    /// Puts `header` in a bar-high strip at the top, above a scroll view that scrolls under it. An inset, not a row
    /// above the scroll view: a scroll view reaches up under the title bar and would take the header's clicks. The
    /// content starts below the fade too, so only what has scrolled fades, never the first line at rest.
    func pinnedHeader<Header: View>(@ViewBuilder _ header: () -> Header) -> some View {
        safeAreaInset(edge: .top, spacing: 0) { Color.clear.frame(height: Metrics.bar + Metrics.barFade) }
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
