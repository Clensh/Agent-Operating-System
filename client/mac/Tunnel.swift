import Foundation

enum Destination: String {
    case console = "/"
    case desktop = "/desktop.html"
    case t3 = "/?launch=t3"
}

/// A single multiplexed SSH connection carries two local forwards. The only
/// command allowed by sshd on this identity returns a short-lived grant.
@MainActor
final class Tunnel {
    private let folder = FileManager.default.homeDirectoryForCurrentUser
        .appendingPathComponent(".config/agent-os")
    private var ssh: Process?
    private var retries = 0
    private var generation = 0
    private var control: URL?
    private var connecting = false
    private(set) var ready = false
    var changed: (String) -> Void = { _ in }
    var connected: () -> Void = {}

    private func process(_ args: [String]) -> Process {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/usr/bin/ssh")
        p.arguments = ["-F", folder.appendingPathComponent("config").path, "-T",
                       "-S", control!.path] + args + ["agent-os"]
        p.standardInput = FileHandle.nullDevice
        p.standardOutput = FileHandle.nullDevice
        p.standardError = FileHandle.nullDevice
        return p
    }

    func start() {
        guard ssh == nil && !connecting else { return }
        guard FileManager.default.isReadableFile(atPath: folder.appendingPathComponent("config").path) else {
            changed("Connection profile missing")
            return
        }
        connecting = true
        generation += 1
        let current = generation
        let path = folder.appendingPathComponent("link-\(ProcessInfo.processInfo.processIdentifier)")
        control = path
        changed("Connecting…")
        let p = process(["-M", "-N", "-o", "ExitOnForwardFailure=yes",
                         "-L", "127.0.0.1:4710:/run/agent-os-link/console.sock",
                         "-L", "127.0.0.1:4773:/run/agent-os-link/t3.sock"])
        let errors = Pipe()
        p.standardError = errors
        p.terminationHandler = { [weak self] _ in
            let bytes = errors.fileHandleForReading.readDataToEndOfFile()
            let text = String(decoding: bytes, as: UTF8.self)
            Task { @MainActor in
                guard let self, self.generation == current else { return }
                self.ssh = nil
                self.ready = false
                self.connecting = false
                if text.contains("Address already in use") { self.changed("Local port 4710 or 4773 is in use"); return }
                if text.contains("Permission denied") || text.contains("Host key verification failed") {
                    self.changed("SSH identity or host key rejected")
                    return
                }
                self.changed("Connection lost. Retrying…")
                let wait = min(30, 1 << min(5, self.retries))
                self.retries += 1
                try? await Task.sleep(for: .seconds(wait))
                if self.generation == current { self.start() }
            }
        }
        do { try p.run(); ssh = p }
        catch { connecting = false; changed("Unable to run OpenSSH"); return }
        Task { @MainActor in
            for _ in 0..<120 {
                try? await Task.sleep(for: .milliseconds(100))
                guard generation == current && p.isRunning else { return }
                if FileManager.default.fileExists(atPath: path.path) {
                    let check = process(["-O", "check"])
                    do { try check.run(); check.waitUntilExit() } catch { continue }
                    guard check.terminationStatus == 0 else { continue }
                    ready = true
                    connecting = false
                    retries = 0
                    changed("Connected privately")
                    connected()
                    return
                }
            }
            if generation == current { p.terminate() }
        }
    }

    func link(to destination: Destination) async -> URL? {
        guard ready, let ssh, ssh.isRunning else { return nil }
        let current = generation
        let result = Pipe()
        let p = process(["-o", "ProxyCommand=false"])
        p.standardOutput = result
        let key = await withCheckedContinuation { (done: CheckedContinuation<String?, Never>) in
            p.terminationHandler = { proc in
                let data = result.fileHandleForReading.readDataToEndOfFile()
                let output = String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
                let valid = output.range(of: #"^grant\.[0-9]+\.[a-f0-9]{32}\.[a-zA-Z0-9_-]{43}$"#,
                                         options: .regularExpression) != nil
                done.resume(returning: proc.terminationStatus == 0 && valid ? output : nil)
            }
            do { try p.run() } catch { done.resume(returning: nil) }
        }
        guard let key, generation == current, ssh.isRunning else { return nil }
        return URL(string: "http://127.0.0.1:4710\(destination.rawValue)#\(key)")
    }

    func stop() {
        generation += 1
        ready = false
        connecting = false
        if let ssh, ssh.isRunning { ssh.terminate(); ssh.waitUntilExit() }
        ssh = nil
        if let control { try? FileManager.default.removeItem(at: control) }
    }
}
