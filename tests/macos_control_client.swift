// Built by macos_control_client.py with ControlClient.swift: one command per run, reply as JSON.
import Foundation

@main struct ControlProbe {
    static func main() {
        let command = CommandLine.arguments.dropFirst().first ?? "status"
        do {
            let reply = try ControlClient.request(command)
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
