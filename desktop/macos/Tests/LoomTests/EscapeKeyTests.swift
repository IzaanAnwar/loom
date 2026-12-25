import AppKit
import SwiftUI
import Testing
@testable import Loom

/// What a test window shows: a panel, and a palette over it.
@MainActor @Observable
final class Layers {
    var panel = false
    var palette = false
    /// Times the panel's close ran.
    var panelCloses = 0
    /// The panel's close reopens it at once, as a thread clicked again while it animates shut does.
    var reopensOnClose = false
}

/// A page with an item panel and a palette Esc may close, as the main window has.
private struct LayeredPage: View {
    let layers: Layers

    var body: some View {
        VStack {
            Text("Page")
            if layers.panel { Text("Panel") }
            if layers.palette { Text("Palette") }
        }
        .closesOnEscape(layers.panel) {
            layers.panelCloses += 1
            layers.panel = false
            if layers.reopensOnClose { layers.panel = true }
        }
        .overlay { Color.clear.closesOnEscape(layers.palette) { layers.palette = false } }
    }
}

@MainActor @Suite(.serialized)
struct EscapeKeyTests {
    /// An Esc nobody uses never reaches the window, so a full-screen window stays in full screen.
    @Test func unusedEscapeNeverReachesTheWindow() {
        let keys = KeyHost(Text("Nothing open").escapeStaysInWindow())
        keys.window.makeFirstResponder(keys.host)
        keys.press(.escape)
        #expect(!keys.window.tookEscape)
        keys.close()
    }

    /// With no view holding the keyboard the window is first responder itself; the app's key monitor still takes the
    /// Esc before the window does and closes the top layer.
    @Test func escapeIsTakenWhenTheWindowIsFirstResponder() {
        let layers = Layers()
        layers.panel = true
        let keys = KeyHost(LayeredPage(layers: layers).escapeStaysInWindow())
        keys.window.makeFirstResponder(nil)
        #expect(keys.window.firstResponder === keys.window)
        NSApplication.shared.sendEvent(keys.event(.escape))
        keys.settle()
        #expect(!layers.panel)
        #expect(!keys.window.tookEscape)
        keys.close()
    }

    /// Without the guard the same Esc reaches the window: the test above would see AppKit's answer.
    @Test func escapeReachesAnUnguardedWindow() {
        let keys = KeyHost(Text("Nothing open"))
        keys.window.makeFirstResponder(keys.host)
        keys.press(.escape)
        #expect(keys.window.tookEscape)
        keys.close()
    }

    /// Esc closes the topmost layer only, one per press, and is consumed each time.
    @Test func escapeClosesTheTopmostLayerOnly() {
        let layers = Layers()
        let keys = KeyHost(LayeredPage(layers: layers).escapeStaysInWindow())
        keys.window.makeFirstResponder(keys.host)
        layers.panel = true
        keys.settle()
        layers.palette = true
        keys.settle()
        keys.press(.escape)
        #expect(!layers.palette)
        #expect(layers.panel)
        keys.press(.escape)
        #expect(!layers.panel)
        keys.press(.escape)
        #expect(!keys.window.tookEscape)
        keys.close()
    }

    /// A layer stays listed until its own state says it closed: Esc calls its close, and `closesOnEscape` removes it.
    @Test func closingLeavesTheLayerUntilItsStateChanges() {
        let layers = EscapeLayers()
        let id = UUID()
        var closes = 0
        layers.open(id) { closes += 1 }
        #expect(layers.closeTop())
        #expect(closes == 1 && layers.count == 1)
        layers.remove(id)
        #expect(!layers.closeTop())
        #expect(closes == 1)
    }

    /// A panel reopened while it closes (its state never read as shut) still closes on the next Esc.
    @Test func aLayerReopenedWhileItClosesStillTakesEscape() {
        let layers = Layers()
        layers.reopensOnClose = true
        let keys = KeyHost(LayeredPage(layers: layers).escapeStaysInWindow())
        keys.window.makeFirstResponder(keys.host)
        layers.panel = true
        keys.settle()
        keys.press(.escape)
        #expect(layers.panelCloses == 1 && layers.panel)
        layers.reopensOnClose = false
        keys.press(.escape)
        #expect(layers.panelCloses == 2)
        #expect(!layers.panel)
        #expect(!keys.window.tookEscape)
        keys.close()
    }

    /// Holding Esc sends repeats: only the first press closes a layer, and none reaches the window.
    @Test func heldEscapeClosesOneLayer() {
        let layers = Layers()
        let keys = KeyHost(LayeredPage(layers: layers).escapeStaysInWindow())
        keys.window.makeFirstResponder(keys.host)
        layers.panel = true
        keys.settle()
        layers.palette = true
        keys.settle()
        keys.press(.escape)
        keys.press(.escape, repeating: true)
        keys.press(.escape, repeating: true)
        #expect(!layers.palette)
        #expect(layers.panel, "the repeats closed nothing more")
        #expect(!keys.window.tookEscape)
        keys.window.makeFirstResponder(nil)
        NSApplication.shared.sendEvent(keys.event(.escape, repeating: true))
        keys.settle()
        #expect(layers.panel, "nor through the key monitor")
        keys.close()
    }

    /// AppKit can set the window's chain again after the guard went in: becoming key puts the catcher back.
    @Test func becomingKeyPutsTheGuardBack() {
        let keys = KeyHost(Text("Nothing open").escapeStaysInWindow())
        keys.window.makeFirstResponder(keys.host)
        keys.host.nextResponder = keys.window
        keys.becomeKey()
        keys.press(.escape)
        #expect(!keys.window.tookEscape)
        keys.close()
    }

    /// The guarded views built first and set as the window's content after it became key: Esc still stays inside.
    @Test func contentSetAfterTheWindowIsKeyIsGuarded() async {
        let keys = KeyHost(Text("Placeholder"))
        keys.becomeKey()
        let layers = Layers()
        layers.panel = true
        let host = NSHostingView(rootView: LayeredPage(layers: layers).escapeStaysInWindow().frame(width: 900, height: 640))
        host.layoutSubtreeIfNeeded()
        keys.window.contentView = host
        keys.settle()
        await keys.settleQueue()
        keys.window.makeFirstResponder(host)
        let event = keys.event(.escape)
        if !keys.window.performKeyEquivalent(with: event) { keys.window.sendEvent(event) }
        keys.settle()
        #expect(!layers.panel)
        #expect(!keys.window.tookEscape)
        keys.window.contentView = nil
        keys.window.close()
    }
}
