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
            Image(systemName: presence.state == .notRunning ? (worker.running ? "circle.fill" : "circle.dashed") : presence.symbol)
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
