// Built by macos_control_client.py with ControlClient.swift: one command per run, reply as JSON.
import Foundation

@main struct ControlProbe {
    static func main() {
        let arguments = Array(CommandLine.arguments.dropFirst())
        let command = arguments.first ?? "status"
        // Optional key=value pairs after the command, such as `queue project=monti mode=auto`.
        var fields: [String: String] = [:]
        for pair in arguments.dropFirst() {
            let parts = pair.split(separator: "=", maxSplits: 1).map(String.init)
            if parts.count == 2 { fields[parts[0]] = parts[1] }
        }
        do {
            let reply = try ControlClient.request(command, fields: fields)
            let data = try JSONSerialization.data(withJSONObject: reply)
            print(String(data: data, encoding: .utf8) ?? "{}")
        } catch let failure as ControlClient.Failure {
            print(failure.notRunning ? "NOT_RUNNING" : "FAILED \(failure.message)")
            exit(2)
        } catch {
            print("FAILED \(error.localizedDescription)")
            exit(1)
        }
    }
}
