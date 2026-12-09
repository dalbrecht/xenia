import SwiftUI
import AppKit

@main
struct XeniaWorkerApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var appDelegate
    @StateObject private var worker = WorkerManager()
    @StateObject private var presence = WorkerPresence()
    @StateObject private var service = BackgroundService()
    var body: some Scene {
        WindowGroup("Xenia Worker") { ContentView(worker: worker).frame(minWidth: 520, minHeight: 580).onAppear { appDelegate.worker = worker } }
        MenuBarExtra {
            WorkerPanel(worker: worker, presence: presence, service: service)
        } label: {
            let symbol = presence.state == .notRunning ? (worker.running ? "circle.fill" : "circle.dashed") : presence.symbol
            Group {
                // Why: an orange ring while a remote terminal is open, so someone at this Mac can see it.
                // The menu bar flattens SwiftUI overlays into a monochrome template, so the ring is drawn into an image.
                if !presence.terminals.isEmpty, let ringed = TerminalRing.image(symbol: symbol) {
                    Image(nsImage: ringed)
                } else {
                    Image(systemName: symbol)
                }
            }
            .onAppear { presence.start() }
        }
        .menuBarExtraStyle(.window)
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    weak var worker: WorkerManager?
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard let worker, worker.running || worker.pairing else { return .terminateNow }
        worker.quit()
        return .terminateCancel
    }
}

/// A menu bar symbol with an orange ring (Airframe `terminal-ring`) around it, as a non-template image.
enum TerminalRing {
    static func image(symbol: String) -> NSImage? {
        guard let base = NSImage(systemSymbolName: symbol, accessibilityDescription: "Remote terminal open") else { return nil }
        let side: CGFloat = 18
        let image = NSImage(size: NSSize(width: side, height: side), flipped: false) { rect in
            let ring = NSColor(DesignTokens.terminalRing)
            let tinted = base.withSymbolConfiguration(.init(paletteColors: [ring])) ?? base
            tinted.draw(in: rect.insetBy(dx: 4, dy: 4))
            ring.setStroke()
            let path = NSBezierPath(ovalIn: rect.insetBy(dx: 1, dy: 1))
            path.lineWidth = 2
            path.stroke()
            return true
        }
        image.isTemplate = false
        image.accessibilityDescription = "Xenia Worker: remote terminal open"
        return image
    }
}
