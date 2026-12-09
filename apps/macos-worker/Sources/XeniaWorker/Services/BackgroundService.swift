import Foundation

/// Installs and updates the background worker service (launch agent `org.xenia.host.worker`
/// plus its hourly updater) from the app, so the worker keeps running when the app quits.
/// The app hands over its own pairing: `xenia-engine worker adopt` writes the credential and
/// local permissions to `~/.xenia-worker`, then the bundled `xenia-host.py` installs the latest
/// release and the agents. All checks and file writing live in those two tested tools; this
/// type only runs them and reports what they said.
@MainActor final class BackgroundService: ObservableObject {
    @Published private(set) var busy = false
    /// True only when the agent exists and the host reports an installed release; a failed
    /// first start leaves the agent file but no release, and must still offer Install.
    @Published private(set) var installed = false
    @Published private(set) var version: String?
    @Published var message = ""

    static let agentLabel = "org.xenia.host.worker"

    /// Where the app's own engine keeps its database (and so its undelivered reports).
    static func appDatabase() -> URL? {
        if let override = ProcessInfo.processInfo.environment["XENIA_WORKER_DATA_DIR"], !override.isEmpty {
            return URL(fileURLWithPath: override, isDirectory: true).appendingPathComponent("worker.db")
        }
        return FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first?
            .appendingPathComponent("XeniaWorker", isDirectory: true).appendingPathComponent("worker.db")
    }

    static func agentInstalled() -> Bool {
        FileManager.default.fileExists(atPath: NSHomeDirectory() + "/Library/LaunchAgents/\(agentLabel).plist")
    }

    private static var hostScript: URL? { Bundle.main.url(forResource: "xenia-host", withExtension: "py") }
    private static var engine: URL? {
        Bundle.main.executableURL?.deletingLastPathComponent().appendingPathComponent("xenia-engine")
    }

    struct Failure: LocalizedError {
        let message: String
        var errorDescription: String? { message }
    }

    /// Runs a tool and returns its standard output; a non-zero exit throws with its last
    /// error line (xenia-host.py prints a JSON `error`, the engine prints plain text).
    nonisolated static func run(_ executable: URL, _ arguments: [String], environment: [String: String], input: String? = nil) throws -> String {
        let process = Process()
        process.executableURL = executable
        process.arguments = arguments
        process.environment = environment
        // Why: standard error goes to a file, so a chatty tool can never fill a pipe we are not reading.
        let errorsFile = FileManager.default.temporaryDirectory.appendingPathComponent("xenia-host-\(UUID().uuidString).log")
        FileManager.default.createFile(atPath: errorsFile.path, contents: nil, attributes: [.posixPermissions: 0o600])
        defer { try? FileManager.default.removeItem(at: errorsFile) }
        let errors = try FileHandle(forWritingTo: errorsFile)
        defer { try? errors.close() }
        let output = Pipe(), stdin = Pipe()
        process.standardOutput = output
        process.standardError = errors
        process.standardInput = stdin
        try process.run()
        if let input { stdin.fileHandleForWriting.write(Data((input + "\n").utf8)) }
        try? stdin.fileHandleForWriting.close()
        let out = output.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        let err = (try? Data(contentsOf: errorsFile)) ?? Data()
        let text = String(decoding: out, as: UTF8.self)
        guard process.terminationStatus == 0 else {
            // xenia-host.py exits 1 after a rollback, with the outcome on standard output.
            let outcome = parse(text)
            if outcome["result"] as? String == "rolled_back" {
                throw Failure(message: "Version \(outcome["to"] as? String ?? "?") did not start, so the worker went back to \(outcome["from"] as? String ?? "the previous version").")
            }
            let line = String(decoding: err, as: UTF8.self).split(separator: "\n").last.map(String.init) ?? ""
            let parsed = (try? JSONSerialization.jsonObject(with: Data(line.utf8))) as? [String: Any]
            throw Failure(message: parsed?["error"] as? String ?? (line.isEmpty ? "The installer stopped (exit \(process.terminationStatus))." : line))
        }
        return text
    }

    /// The environment the service keeps: only what the worker needs, never the token or the
    /// app's XENIA_ALLOW_* settings (those go into worker.json, where `xenia worker allow` can change them).
    static func serviceEnvironment(defaults: UserDefaults = .standard) -> [String: String] {
        let extra = defaults.string(forKey: "runnerPath") ?? ""
        var environment = [
            "HOME": NSHomeDirectory(),
            "PATH": [extra, NSHomeDirectory() + "/.local/bin", "/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"].filter { !$0.isEmpty }.joined(separator: ":"),
            "XENIA_PROJECTS_ROOT": NSString(string: defaults.string(forKey: "root") ?? "~/projects").expandingTildeInPath,
        ]
        if defaults.bool(forKey: "codexInteractive") { environment["XENIA_CODEX_APP_SERVER"] = "1" }
        if defaults.bool(forKey: "claudeInteractive") { environment["XENIA_CLAUDE_CONTROL"] = "1" }
        return environment
    }

    /// The app's local permissions, read by `worker adopt` into worker.json's policy.
    static func permissionEnvironment(defaults: UserDefaults = .standard) -> [String: String] {
        [
            "XENIA_ALLOW_CODEX": (defaults.object(forKey: "allowCodex") as? Bool ?? true) ? "1" : "0",
            "XENIA_ALLOW_CLAUDE": (defaults.object(forKey: "allowClaude") as? Bool ?? true) ? "1" : "0",
            "XENIA_ALLOW_PROJECT_CHECKOUT": defaults.bool(forKey: "allowCheckout") ? "1" : "0",
            "XENIA_ALLOW_SETUP_SCRIPTS": defaults.bool(forKey: "allowSetup") ? "1" : "0",
            "XENIA_ALLOW_CONTAINERS": defaults.bool(forKey: "allowContainers") ? "1" : "0",
            "XENIA_ALLOW_TERMINAL": defaults.bool(forKey: "allowTerminal") ? "1" : "0",
            "XENIA_ALLOWED_PROJECTS": defaults.string(forKey: "allowedProjects") ?? "",
            "XENIA_CAPACITY": String(max(1, defaults.integer(forKey: "capacity"))),
        ]
    }

    /// Hands the app's pairing to the service and installs it. The app's own worker must be stopped.
    func install(token: String) {
        let defaults = UserDefaults.standard
        let node = defaults.string(forKey: "node") ?? ""
        let name = defaults.string(forKey: "name") ?? ""
        let controller = defaults.string(forKey: "controllerURL") ?? ""
        guard !controller.isEmpty else {
            message = "Set the controller's HTTPS address in Settings first; an SSH tunnel only works while the app runs."
            return
        }
        guard !node.isEmpty, !token.isEmpty else { message = "Pair this Mac first (Settings > Request access)."; return }
        guard let engine = Self.engine, let script = Self.hostScript else {
            message = "This app is missing its worker engine or installer; download it again."
            return
        }
        busy = true
        message = "Installing the background worker…"
        let service = Self.serviceEnvironment(defaults: defaults)
        let permissions = Self.permissionEnvironment(defaults: defaults)
        let database = Self.appDatabase()?.path
        Task {
            let result: Result<String, Error> = await Task.detached {
                Result {
                    var name = name
                    if name.isEmpty { name = node }
                    var adopt = ["worker", "adopt", "--controller", controller, "--node-id", node, "--name", name]
                    // Carries the app's undelivered reports over to the service.
                    if let database { adopt += ["--database", database] }
                    _ = try Self.run(engine, adopt,
                                     environment: service.merging(permissions) { $1 }, input: token)
                    return try Self.run(URL(fileURLWithPath: "/usr/bin/python3"), [script.path, "install", "worker"], environment: service)
                }
            }.value
            busy = false
            refresh()
            switch result {
            case .success(let output):
                version = Self.parse(output)["to"] as? String
                message = "Installed. The worker now runs in the background and updates itself; quitting this app no longer stops it."
            case .failure(let error):
                message = "Could not install the background worker: \(error.localizedDescription)"
            }
        }
    }

    /// Installs a newer release now instead of waiting for the hourly check.
    func update() { runHost(["update"], busyMessage: "Checking for updates…") { [weak self] outcome in
        guard let self else { return nil }
        switch outcome["result"] as? String {
        case "updated": self.version = outcome["to"] as? String; return "Updated to \(outcome["to"] as? String ?? "the latest release")."
        case "up_to_date": return "Already up to date."
        case "deferred": return "The worker is busy; it updates to \(outcome["to"] as? String ?? "the new version") once its runs finish."
        case "skipped": return "\(outcome["version"] as? String ?? "The latest version") failed to start here before, so it is skipped."
        default: return "Checked for updates."
        }
    } }

    /// Reads the installed version.
    func refresh() {
        guard Self.agentInstalled() else { installed = false; version = nil; return }
        runHost(["status"], busyMessage: nil) { [weak self] outcome in
            let release = outcome["installed"] as? String
            self?.version = release
            self?.installed = release != nil
            return nil
        }
    }

    private func runHost(_ arguments: [String], busyMessage: String?, describe: @escaping ([String: Any]) -> String?) {
        guard let script = Self.hostScript, !busy else { return }
        if let busyMessage { busy = true; message = busyMessage }
        let environment = Self.serviceEnvironment()
        Task {
            let result: Result<String, Error> = await Task.detached {
                Result { try Self.run(URL(fileURLWithPath: "/usr/bin/python3"), [script.path] + arguments, environment: environment) }
            }.value
            if busyMessage != nil { busy = false }
            switch result {
            case .success(let output):
                if let text = describe(Self.parse(output)) { message = text }
            case .failure(let error):
                message = error.localizedDescription
            }
        }
    }

    nonisolated static func parse(_ output: String) -> [String: Any] {
        (try? JSONSerialization.jsonObject(with: Data(output.utf8))) as? [String: Any] ?? [:]
    }
}
