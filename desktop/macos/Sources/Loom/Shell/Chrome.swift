import AppKit
import SwiftUI

/// The main window's frame: content under a transparent title bar, and an empty unified toolbar, so the traffic lights
/// sit centred in the 52 pt bar as in Notes and Safari while every control in the bar is the page's own. It tells the
/// shell when the window fills the screen.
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
    var fullScreen: (Bool) -> Void = { _ in }
    private var watching: [NSObjectProtocol] = []

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        watching.forEach(NotificationCenter.default.removeObserver)
        watching = []
        guard let window else { return }
        window.styleMask.insert(.fullSizeContentView)
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden
        window.isMovableByWindowBackground = false
        if window.toolbar == nil {
            let toolbar = NSToolbar(identifier: "loom.main")
            toolbar.showsBaselineSeparator = false
            toolbar.allowsUserCustomization = false
            window.toolbar = toolbar
        }
        window.toolbarStyle = .unified
        for (name, isFull) in [(NSWindow.willEnterFullScreenNotification, true), (NSWindow.willExitFullScreenNotification, false)] {
            watching.append(NotificationCenter.default.addObserver(forName: name, object: window, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.fullScreen(isFull) }
            })
        }
        fullScreen(window.styleMask.contains(.fullScreen))
    }
}

/// Empty room in a bar: drags the window, and a double-click zooms or minimises it as System Settings says.
struct WindowDragArea: NSViewRepresentable {
    func makeNSView(context: Context) -> DragView { DragView() }
    func updateNSView(_ view: DragView, context: Context) {}
}

final class DragView: NSView {
    override var mouseDownCanMoveWindow: Bool { false }

    override func mouseDown(with event: NSEvent) {
        guard let window else { return }
        if event.clickCount == 2 {
            switch UserDefaults.standard.string(forKey: "AppleActionOnDoubleClick") {
            case "Minimize": window.performMiniaturize(nil)
            case "None": break
            default: window.performZoom(nil)
            }
        } else {
            window.performDrag(with: event)
        }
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
