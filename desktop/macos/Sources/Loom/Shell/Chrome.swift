import AppKit
import SwiftUI

/// The main window's frame: content under a transparent title bar and no toolbar at all, so nothing AppKit draws can
/// lie over the page: a toolbar draws an opaque strip across the top in full screen, and a scroll edge under it in a
/// window. The traffic lights are moved down to sit centred in the 52 pt bar, as in Notes and Safari, and put back
/// there whenever AppKit lays the title bar out again. It tells the shell when the window fills the screen.
struct WindowChrome: NSViewRepresentable {
    let shell: Shell

    func makeNSView(context: Context) -> ChromeView {
        let view = ChromeView()
        view.fullScreen = { [shell] in shell.fullScreen = $0 }
        return view
    }

    func updateNSView(_ view: ChromeView, context: Context) {}
}

final class ChromeView: NSView {
    /// The bar the traffic lights are centred in, and where the first of them starts.
    static let barHeight: CGFloat = 52
    static let lightsLeft: CGFloat = 20

    var fullScreen: (Bool) -> Void = { _ in }
    private var watching: [NSObjectProtocol] = []
    private var placing = false

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        watching.forEach(NotificationCenter.default.removeObserver)
        watching = []
        guard let window else { return }
        window.styleMask.insert(.fullSizeContentView)
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden
        window.isMovableByWindowBackground = false
        window.toolbar = nil
        for (name, isFull) in [(NSWindow.willEnterFullScreenNotification, true), (NSWindow.willExitFullScreenNotification, false)] {
            watching.append(NotificationCenter.default.addObserver(forName: name, object: window, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.fullScreen(isFull) }
            })
        }
        // AppKit lays the title bar out again on each of these and puts the lights back at the top.
        let relayout: [Notification.Name] = [
            NSWindow.didResizeNotification, NSWindow.didEndLiveResizeNotification, NSWindow.didExitFullScreenNotification,
            NSWindow.didChangeScreenNotification, NSWindow.didChangeBackingPropertiesNotification,
            NSWindow.didBecomeKeyNotification, NSWindow.didResignKeyNotification, NSWindow.didBecomeMainNotification,
        ]
        for name in relayout {
            watching.append(NotificationCenter.default.addObserver(forName: name, object: window, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.placeLights() }
            })
        }
        if let titlebar = titlebar {
            titlebar.postsFrameChangedNotifications = true
            watching.append(NotificationCenter.default.addObserver(forName: NSView.frameDidChangeNotification, object: titlebar, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.placeLights() }
            })
        }
        fullScreen(window.styleMask.contains(.fullScreen))
        placeLights()
    }

    /// The view holding the title bar and its buttons.
    private var titlebar: NSView? { window?.standardWindowButton(.closeButton)?.superview?.superview }

    /// Makes the title bar 52 pt tall and centres the buttons in it, keeping their own spacing. Full screen keeps
    /// AppKit's own title bar, which slides in with the menu bar.
    func placeLights() {
        guard !placing, let window, !window.styleMask.contains(.fullScreen), let titlebar, let frame = titlebar.superview else { return }
        placing = true
        defer { placing = false }
        // SwiftUI may hand the window a toolbar of its own later; it would draw the strip this view exists to prevent.
        if window.toolbar != nil { window.toolbar = nil }
        let height = Self.barHeight
        let wanted = NSRect(x: 0, y: frame.bounds.height - height, width: frame.bounds.width, height: height)
        if titlebar.frame != wanted { titlebar.frame = wanted }
        let buttons = [NSWindow.ButtonType.closeButton, .miniaturizeButton, .zoomButton].compactMap(window.standardWindowButton)
        guard let first = buttons.first, let holder = first.superview else { return }
        if holder.frame != titlebar.bounds { holder.frame = titlebar.bounds }
        let shift = Self.lightsLeft - first.frame.minX
        for button in buttons {
            let origin = NSPoint(x: button.frame.minX + shift, y: ((height - button.frame.height) / 2).rounded())
            if button.frame.origin != origin { button.setFrameOrigin(origin) }
        }
    }
}

/// Empty room in a bar: drags the window, and a double-click zooms or minimises it as System Settings says. Drawn by
/// SwiftUI, not an AppKit view: an AppKit view would sit above the bar's own buttons and take their clicks.
struct WindowDragArea: View {
    var body: some View {
        Color.clear
            .contentShape(Rectangle())
            .gesture(WindowDragGesture())
            .onTapGesture(count: 2) {
                guard let window = NSApp.keyWindow ?? NSApp.mainWindow else { return }
                switch UserDefaults.standard.string(forKey: "AppleActionOnDoubleClick") {
                case "Minimize": window.performMiniaturize(nil)
                case "None": break
                default: window.performZoom(nil)
                }
            }
            .accessibilityHidden(true)
    }
}

/// A thin strip on a column's edge that resizes it by dragging; the width it lands on is kept for next time.
struct ResizeHandle: View {
    @Binding var width: Double
    let range: ClosedRange<Double>
    /// The column grows when dragged to the right (the sidebar) or to the left (the item panel).
    let growsRight: Bool
    @State private var start: Double?

    var body: some View {
        Color.clear
            .frame(width: 8)
            .contentShape(Rectangle())
            .onHover { inside in
                if inside { NSCursor.columnResize.push() } else { NSCursor.pop() }
            }
            .gesture(DragGesture(minimumDistance: 1, coordinateSpace: .global)
                .onChanged { drag in
                    let base = start ?? width
                    start = base
                    let moved = growsRight ? drag.translation.width : -drag.translation.width
                    width = min(max(base + moved, range.lowerBound), range.upperBound)
                }
                .onEnded { _ in start = nil })
            .accessibilityHidden(true)
    }
}
