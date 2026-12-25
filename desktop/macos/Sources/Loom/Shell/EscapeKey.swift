import AppKit
import SwiftUI

/// The things Esc can close in one window, newest last: Esc closes the topmost one only.
@MainActor
final class EscapeLayers {
    private var layers: [(id: UUID, close: () -> Void)] = []

    var count: Int { layers.count }

    func open(_ id: UUID, close: @escaping () -> Void) {
        if let at = layers.firstIndex(where: { $0.id == id }) {
            layers[at].close = close
        } else {
            layers.append((id, close))
        }
    }

    func remove(_ id: UUID) {
        layers.removeAll { $0.id == id }
    }

    /// Closes the topmost layer; false when none is open. The layer stays listed until its own state says it closed
    /// (`closesOnEscape` removes it then), so one reopened while it animates shut still closes on the next Esc. A page
    /// with its own Esc, such as the town's web view, calls this to close the window's top layer.
    @discardableResult
    func closeTop() -> Bool {
        guard let top = layers.last else { return false }
        top.close()
        return true
    }
}

extension EnvironmentValues {
    @Entry var escapeLayers: EscapeLayers?
}

extension View {
    /// Registers a panel, popover or thread as closable by Esc while `isOpen`; the newest open one closes first.
    func closesOnEscape(_ isOpen: Bool, close: @escaping () -> Void) -> some View {
        modifier(EscapeLayer(isOpen: isOpen, close: close))
    }

    /// Keeps Esc inside this window: an Esc no view used closes the topmost layer and is consumed, so it never reaches
    /// the window, where AppKit would leave full screen.
    func escapeStaysInWindow() -> some View {
        modifier(EscapeRoot())
    }

    /// A sheet's Esc: it closes the sheet whatever buttons the sheet shows, and never reaches the window under it.
    func closesSheetOnEscape(_ close: @escaping () -> Void) -> some View {
        closesOnEscape(true, close: close).escapeStaysInWindow()
    }
}

private struct EscapeLayer: ViewModifier {
    let isOpen: Bool
    let close: () -> Void
    @Environment(\.escapeLayers) private var layers
    @State private var id = UUID()

    func body(content: Content) -> some View {
        content
            .onChange(of: isOpen, initial: true) { _, open in
                if open { layers?.open(id, close: close) } else { layers?.remove(id) }
            }
            .onDisappear { layers?.remove(id) }
    }
}

private struct EscapeRoot: ViewModifier {
    @State private var layers = EscapeLayers()

    func body(content: Content) -> some View {
        content
            .environment(\.escapeLayers, layers)
            .background(EscapeGuard(layers: layers))
    }
}

/// Puts an `EscapeCatcher` in its window's responder chain, between the content view and the window.
struct EscapeGuard: NSViewRepresentable {
    let layers: EscapeLayers

    func makeNSView(context: Context) -> EscapeGuardView {
        let view = EscapeGuardView()
        view.catcher.dismiss = { [layers] in layers.closeTop() }
        return view
    }

    func updateNSView(_ view: EscapeGuardView, context: Context) {}
}

final class EscapeGuardView: NSView {
    let catcher = EscapeCatcher()
    private var monitor: Any?
    private var becameKey: NSObjectProtocol?

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        stopWatching()
        guard let window else { return }
        catcher.insert(in: window)
        // Set as the window's content in the same pass, the content view may not be this one's yet.
        Task { [weak self] in
            if let self, let window = self.window { self.catcher.insert(in: window) }
        }
        // The views can be built before they are the window's content, and AppKit can set the chain again: each time
        // the window becomes key the catcher goes back in (inserting it again is a no-op).
        becameKey = NotificationCenter.default.addObserver(forName: NSWindow.didBecomeKeyNotification, object: window,
                                                           queue: .main) { [weak self, weak window] _ in
            MainActor.assumeIsolated {
                if let self, let window { self.catcher.insert(in: window) }
            }
        }
        // With no view holding the keyboard the window itself is first responder and would take Esc directly.
        monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self, weak window] event in
            guard let self, let window, event.window === window, EscapeCatcher.isEscape(event) else { return event }
            // Every Esc checks the catcher is in place before AppKit hands the key on.
            catcher.insert(in: window)
            guard window.firstResponder === window else { return event }
            if !event.isARepeat { catcher.dismiss() }
            return nil
        }
    }

    override func removeFromSuperview() {
        stopWatching()
        super.removeFromSuperview()
    }

    private func stopWatching() {
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
        if let becameKey { NotificationCenter.default.removeObserver(becameKey) }
        becameKey = nil
    }
}

/// The last responder before the window: it takes every Esc and ⌘. that reached it unused and closes the topmost
/// layer, so AppKit's own answer (leaving full screen) never runs.
final class EscapeCatcher: NSResponder {
    var dismiss: () -> Void = {}

    static func isEscape(_ event: NSEvent) -> Bool {
        event.type == .keyDown && event.keyCode == 53
            && event.modifierFlags.intersection(.deviceIndependentFlagsMask).subtracting([.capsLock, .numericPad, .function]).isEmpty
    }

    /// Sits between the window's content view and whatever followed it. Inserting it again is a no-op, wherever in
    /// the chain it already is.
    func insert(in window: NSWindow) {
        guard let content = window.contentView else { return }
        var next = content.nextResponder
        while let responder = next {
            if responder === self { return }
            next = responder.nextResponder
        }
        nextResponder = content.nextResponder
        content.nextResponder = self
    }

    /// Holding Esc down sends repeats: only the first press closes a layer.
    private static var isRepeat: Bool {
        guard let event = NSApp.currentEvent, event.type == .keyDown else { return false }
        return event.isARepeat
    }

    override func cancelOperation(_ sender: Any?) {
        if !Self.isRepeat { dismiss() }
    }

    override func keyDown(with event: NSEvent) {
        guard Self.isEscape(event) else { return super.keyDown(with: event) }
        if !event.isARepeat { dismiss() }
    }

    override func doCommand(by selector: Selector) {
        guard selector == #selector(cancelOperation(_:)) else { return super.doCommand(by: selector) }
        if !Self.isRepeat { dismiss() }
    }
}
