import SwiftUI

struct ContentView: View {
    @ObservedObject var worker: WorkerManager
    @AppStorage("node") private var node = ""
    @AppStorage("name") private var name = ""
    @AppStorage("root") private var root = "~/projects"
    @AppStorage("controllerURL") private var controllerURL = ""
    @AppStorage("port") private var port = "8080"
    @AppStorage("remotePort") private var remotePort = "8080"
    @AppStorage("sshHost") private var sshHost = ""
    @AppStorage("runnerPath") private var runnerPath = ""
    @AppStorage("capacity") private var capacity = 1
    @AppStorage("codexInteractive") private var codexInteractive = false
    @AppStorage("claudeInteractive") private var claudeInteractive = false
    @AppStorage("allowCodex") private var allowCodex = true
    @AppStorage("allowClaude") private var allowClaude = true
    @AppStorage("allowCheckout") private var allowCheckout = false
    @AppStorage("allowSetup") private var allowSetup = false
    @AppStorage("allowContainers") private var allowContainers = false
    @AppStorage("allowedProjects") private var allowedProjects = ""
    @AppStorage("allowTerminal") private var allowTerminal = false
    @State private var token = ""
    @State private var savedToken = ""
    @State private var message = ""
    @State private var loadingToken = true
    @State private var savingToken = false
    /// The background service already runs this Mac's worker; this form only configures a
    /// worker the app runs itself, so starting one here would be a second worker.
    @State private var backgroundInstalled = BackgroundService.agentInstalled()
    var body: some View {
        // Why: the form's ideal width is wider than the window, and inside a ScrollView it
        // would overflow and be cut off on both sides; pin the content to the window's width.
        GeometryReader { geometry in ScrollView { VStack(alignment: .leading, spacing: DesignTokens.workerGap) {
            if backgroundInstalled && !worker.running {
                Text("This Mac's worker runs in the background and updates itself; use the menu bar panel to pause, rescan or set queues. The settings below are only for a worker this app runs itself.")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            HStack { Image(systemName: worker.running ? "circle.fill" : "circle").foregroundStyle(worker.running ? .green : .secondary); Text(worker.status); Spacer(); Button(worker.running ? "Stop worker" : "Start worker") { worker.running ? worker.stop() : saveAndStart() }.disabled(worker.stopping || worker.pairing || worker.accessingKeychain || loadingToken || savingToken || (backgroundInstalled && !worker.running)) }
            Text("Stopping waits for active jobs to finish.").font(.caption).foregroundStyle(.secondary)
            Form {
                TextField("Node ID", text: $node)
                TextField("Node name", text: $name)
                TextField("Projects directory", text: $root)
                Stepper("Maximum concurrent workers: \(capacity)", value: $capacity, in: 1...64)
                TextField("Controller HTTPS URL", text: $controllerURL, prompt: Text("Blank uses a local controller or legacy SSH"))
                if controllerURL.isEmpty {
                TextField("Local controller port", text: $port)
                TextField("SSH host (blank for local controller)", text: $sshHost)
                if !sshHost.isEmpty { TextField("Controller port on SSH host", text: $remotePort) }
                }
                TextField("Additional runner PATH (optional)", text: $runnerPath)
                Section("Local permissions") {
                    Toggle("Allow Codex", isOn: $allowCodex)
                    Toggle("Allow Claude Code", isOn: $allowClaude)
                    Toggle("Allow automatic project checkouts", isOn: $allowCheckout)
                    Toggle("Allow repository setup scripts", isOn: $allowSetup)
                    Toggle("Allow Docker environments and services", isOn: $allowContainers)
                    Toggle("Allow remote terminal", isOn: $allowTerminal)
                        .help("Lets someone signed in to the controller through Tailscale open a shell on this Mac as you. Off by default.")
                    TextField("Allowed project directories", text: $allowedProjects, prompt: Text("Comma-separated; blank allows all"))
                    Text("The controller cannot raise these permissions or the local concurrency limit. Agent file and network access still follow its runner and OS settings.").font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                Toggle("Interactive Codex approvals (experimental)", isOn: $codexInteractive)
                Toggle("Interactive Claude questions and approvals (experimental)", isOn: $claudeInteractive)
                SecureField("Worker credential", text: $token)
            }.disabled(worker.running || worker.pairing || worker.accessingKeychain || loadingToken || savingToken)
            Text("Credential is stored in macOS Keychain. Enter an HTTPS controller URL and request access below. SSH is optional for legacy connections.").font(.caption).foregroundStyle(.secondary)
            Button(worker.pairing ? "Cancel request" : "Request access") {
                if worker.pairing { worker.cancelPairing() } else { requestAccess() }
            }.disabled(worker.running || worker.accessingKeychain || loadingToken || savingToken)
            if !worker.pairingStatus.isEmpty { Text(worker.pairingStatus).font(.callout).textSelection(.enabled) }
            if loadingToken || savingToken { Text("Waiting for Keychain…").font(.caption).foregroundStyle(.secondary) }
            if !message.isEmpty { Text(message).foregroundStyle(.red) }
        }.padding(DesignTokens.workerPadding).frame(width: geometry.size.width, alignment: .leading) } }
        .onAppear { backgroundInstalled = BackgroundService.agentInstalled() }
        .task {
            worker.accessingKeychain = true
            do {
                let stored = try await Task.detached { try SecretStore.load() }.value
                token = stored
                savedToken = stored
            } catch {
                message = "Could not read worker credential from Keychain: \(error.localizedDescription)"
            }
            loadingToken = false
            worker.accessingKeychain = false
        }
    }
    private func requestAccess() {
        node = node.trimmingCharacters(in: .whitespacesAndNewlines)
        controllerURL = controllerURL.trimmingCharacters(in: .whitespacesAndNewlines)
        message = ""
        Task {
            do {
                let credential = try await worker.requestAccess(url: controllerURL.trimmingCharacters(in: .whitespacesAndNewlines), node: node.trimmingCharacters(in: .whitespacesAndNewlines), name: name)
                token = credential
                savingToken = true; worker.accessingKeychain = true
                defer { savingToken = false; worker.accessingKeychain = false }
                try await Task.detached { try SecretStore.save(credential) }.value
                token = credential; savedToken = credential
                worker.pairingStatus = "Approved. Credential saved in Keychain. Choose Start worker."
            } catch { worker.pairingStatus = "Pairing ended: \(error.localizedDescription)" }
        }
    }
    private func saveAndStart() {
        guard !node.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, !root.isEmpty, !token.isEmpty else { message = "Enter a node ID, projects directory and worker credential."; return }
        let credential = token
        if credential == savedToken {
            message = ""
            worker.start(token: credential)
            return
        }
        savingToken = true
        worker.accessingKeychain = true
        Task {
            do {
                try await Task.detached { try SecretStore.save(credential) }.value
                savedToken = credential; savingToken = false; worker.accessingKeychain = false; message = ""; worker.start(token: credential)
            } catch {
                savingToken = false; worker.accessingKeychain = false; message = "Could not save credential: \(error.localizedDescription)"
            }
        }
    }
}
