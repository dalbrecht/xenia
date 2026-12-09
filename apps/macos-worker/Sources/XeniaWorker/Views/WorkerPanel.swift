import AppKit
import SwiftUI

/// The menu bar panel: what this Mac's worker is doing, and Pause, Resume, Rescan and
/// Open controller over its control channel. Quitting the app never stops a background
/// worker service; it only stops a worker this app started itself.
struct WorkerPanel: View {
    @ObservedObject var worker: WorkerManager
    @ObservedObject var presence: WorkerPresence

    var body: some View {
        VStack(alignment: .leading, spacing: DesignTokens.workerGap) {
            HStack(spacing: 8) {
                Image(systemName: presence.symbol)
                VStack(alignment: .leading, spacing: 2) {
                    Text(presence.node.isEmpty ? "Xenia Worker" : presence.node).font(.headline)
                    Text(presence.summary).font(.caption).foregroundStyle(.secondary)
                }
            }
            if presence.state != .notRunning {
                LabeledContent("Allowed here", value: presence.allowed).font(.caption)
                if let controller = presence.controller {
                    LabeledContent("Controller", value: controller.host ?? controller.absoluteString).font(.caption)
                }
                HStack {
                    if presence.state == .paused {
                        Button("Resume") { presence.send("resume") }
                    } else {
                        Button("Pause") { presence.send("pause") }
                    }
                    Button("Rescan") { presence.send("rescan") }
                    if let controller = presence.controller {
                        Button("Open controller") { NSWorkspace.shared.open(controller) }
                    }
                }
            } else {
                Text(worker.status).font(.caption)
                Button(worker.running ? "Stop worker" : "Start worker") { worker.running ? worker.stop() : worker.start() }
                    .disabled(worker.stopping || worker.pairing || worker.accessingKeychain)
            }
            if !presence.message.isEmpty {
                Text(presence.message).font(.caption).foregroundStyle(.secondary)
            }
            Divider()
            HStack {
                Button("Settings…") {
                    NSApplication.shared.activate(ignoringOtherApps: true)
                    NSApplication.shared.windows.first { $0.title == "Xenia Worker" }?.makeKeyAndOrderFront(nil)
                }
                Spacer()
                Button("Quit Xenia Worker") { worker.quit() }
            }
            Text(worker.running ? "Quitting stops the worker this app started, after its runs finish." : "Quitting closes this app only; a background worker keeps running.")
                .font(.caption2).foregroundStyle(.secondary)
        }
        .padding(DesignTokens.workerGap)
        .frame(width: 320)
    }
}
