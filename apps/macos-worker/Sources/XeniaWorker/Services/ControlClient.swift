import Combine
import Darwin
import Foundation

/// Talks to a running `xenia worker` over its private control socket
/// (`~/.xenia-worker/control.sock`): status, pause, resume, rescan, queue and end_terminal.
/// The worker may be this app's own engine or the background service.
enum ControlClient {
    struct Failure: LocalizedError {
        let message: String
        let notRunning: Bool
        var errorDescription: String? { message }
    }

    static func socketPath(environment: [String: String] = ProcessInfo.processInfo.environment) -> String {
        if let path = environment["XENIA_CONTROL_SOCKET"], !path.isEmpty { return path }
        if let home = environment["XENIA_WORKER_HOME"], !home.isEmpty { return home + "/control.sock" }
        return NSHomeDirectory() + "/.xenia-worker/control.sock"
    }

    /// Sends one command and returns the worker's reply. Blocking; call off the main thread.
    static func request(_ command: String, fields: [String: String] = [:], path: String = socketPath()) throws -> [String: Any] {
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { throw Failure(message: "Could not open a local socket.", notRunning: false) }
        defer { Darwin.close(fd) }
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array(path.utf8)
        guard bytes.count < MemoryLayout.size(ofValue: address.sun_path) else {
            throw Failure(message: "The control socket path is too long: \(path)", notRunning: false)
        }
        withUnsafeMutableBytes(of: &address.sun_path) { raw in raw.copyBytes(from: bytes) }
        address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
        var timeout = timeval(tv_sec: 5, tv_usec: 0)
        _ = setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))
        _ = setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))
        let connected = withUnsafePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) }
        }
        guard connected == 0 else {
            throw Failure(message: "No worker is running on this Mac.", notRunning: true)
        }
        var body: [String: String] = fields
        body["command"] = command
        var line = try JSONSerialization.data(withJSONObject: body)
        line.append(0x0a)
        let sent = line.withUnsafeBytes { Darwin.write(fd, $0.baseAddress, $0.count) }
        guard sent == line.count else { throw Failure(message: "The worker did not take the request.", notRunning: false) }
        var reply = Data()
        let size = 4096
        var buffer = [UInt8](repeating: 0, count: size)
        while reply.count < 1_048_576 {
            let count = Darwin.read(fd, &buffer, size)
            if count <= 0 { break }
            reply.append(contentsOf: buffer[0..<count])
            if buffer[0..<count].contains(0x0a) { break }
        }
        guard let object = (try? JSONSerialization.jsonObject(with: reply)) as? [String: Any] else {
            throw Failure(message: "The worker sent no answer.", notRunning: false)
        }
        if object["ok"] as? Bool == false {
            throw Failure(message: object["error"] as? String ?? "The worker refused.", notRunning: false)
        }
        return object
    }
}

/// What the menu bar shows, refreshed from the control channel every few seconds.
@MainActor final class WorkerPresence: ObservableObject {
    enum State: Equatable { case notRunning, unreachable, paused, idle, working(Int) }
    @Published private(set) var state: State = .notRunning
    @Published private(set) var reply: [String: Any] = [:]
    @Published var message = ""
    private var timer: Timer?

    var symbol: String {
        switch state {
        case .notRunning: return "circle.dashed"
        case .unreachable: return "exclamationmark.circle"
        case .paused: return "pause.circle"
        case .idle: return "circle"
        case .working: return "circle.fill"
        }
    }
    var summary: String {
        switch state {
        case .notRunning: return "No worker is running on this Mac"
        case .unreachable: return "Running; the controller is unreachable"
        case .paused: return "Paused: runs in progress finish, nothing new starts"
        case .idle: return "Taking work; nothing running"
        case .working(let count): return "Running \(count) of \(reply["capacity"] as? Int ?? count)"
        }
    }
    var node: String { reply["name"] as? String ?? reply["node"] as? String ?? "" }
    var controller: URL? { (reply["controller"] as? String).flatMap(URL.init(string:)) }
    /// One row per project, as the controller last reported it: `project_id`, `name`,
    /// `mode` (off, on, auto), `state` (ready, blocked, not_checked_out) and `pending`.
    var queues: [[String: Any]] { reply["queues"] as? [[String: Any]] ?? [] }
    /// Remote terminal sessions open on this machine right now; the icon gets an orange ring while any is.
    var terminals: [[String: Any]] { reply["terminals"] as? [[String: Any]] ?? [] }
    var allowed: String {
        let projects = (reply["policy"] as? [String: Any])?["projects"] as? [String] ?? []
        return projects.isEmpty ? "Every project" : projects.joined(separator: ", ")
    }

    func start() {
        guard timer == nil else { return }
        refresh()
        timer = Timer.scheduledTimer(withTimeInterval: 3, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.refresh() }
        }
    }

    func refresh() { send("status") }

    /// Sets this Mac's queue for one project; the worker passes it to the controller.
    func setQueue(project: String, mode: String) {
        send("queue", fields: ["project": project, "mode": mode])
    }

    func send(_ command: String, fields: [String: String] = [:]) {
        Task {
            let result: Result<[String: Any], Error> = await Task.detached {
                Result { try ControlClient.request(command, fields: fields) }
            }.value
            switch result {
            case .success(let value):
                // Why: only status, pause and resume answer with a status snapshot; a rescan
                // acknowledgement must not replace the node, controller and pause state.
                if command == "rescan" || command == "queue" || command == "end_terminal" {
                    message = value["message"] as? String ?? (command == "rescan" ? "Rescan started" : command == "end_terminal" ? "Remote terminal ended" : "Saved")
                    refresh()
                    return
                }
                reply = value
                if command != "status" { message = "" }
                if value["paused"] as? Bool == true { state = .paused }
                else if value["connected"] as? Bool == false { state = .unreachable }
                else if let running = value["running"] as? Int, running > 0 { state = .working(running) }
                else { state = .idle }
                if command == "pause" || command == "resume" { refresh() }
            case .failure(let error):
                if (error as? ControlClient.Failure)?.notRunning == true { state = .notRunning; reply = [:] }
                if command != "status" { message = error.localizedDescription }
            }
        }
    }
}
