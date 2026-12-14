import AppKit

@MainActor
final class AgentApp: NSObject, NSApplicationDelegate {
    private let tunnel = Tunnel()
    private var item: NSStatusItem!
    private let state = NSMenuItem(title: "Connecting…", action: nil, keyEquivalent: "")
    private var requested = !CommandLine.arguments.contains("--menu-only")
    private var opening = false
    private let check = CommandLine.arguments.contains("--check")

    func applicationDidFinishLaunching(_ notification: Notification) {
        item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        let symbol = NSImage(systemSymbolName: "server.rack", accessibilityDescription: "Agent OS")
        item.button?.image = symbol
        item.button?.toolTip = "Agent OS"
        let menu = NSMenu()
        menu.addItem(state)
        menu.addItem(.separator())
        for (title,action,key) in [("Open Agent OS",#selector(openConsole),"o"),
                                   ("Reconnect",#selector(reconnect),"r"),
                                   ("Disconnect and Quit",#selector(quit),"q")] {
            let item = menu.addItem(withTitle: title, action: action, keyEquivalent: key)
            item.target = self
        }
        item.menu = menu
        tunnel.changed = { [weak self] text in
            self?.state.title = text
            self?.item.button?.toolTip = "Agent OS · " + text
        }
        tunnel.connected = { [weak self] in
            guard let self, self.requested else { return }
            self.openConsole()
        }
        tunnel.start()
        if check {
            Task {
                try? await Task.sleep(for: .seconds(25))
                finish(false)
            }
        }
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        openConsole()
        return true
    }

    @objc private func openConsole() {
        guard !opening else { return }
        guard tunnel.ready else { requested = true; tunnel.start(); return }
        opening = true
        requested = false
        Task {
            defer { opening = false }
            guard let url = await tunnel.link() else {
                if check { finish(false) }
                state.title = "Could not issue a sign-in link"
                return
            }
            if check { await verify(url); return }
            if !NSWorkspace.shared.open(url) { state.title = "No default browser found" }
        }
    }

    private func verify(_ url: URL) async {
        let client = URLSession(configuration: .ephemeral)
        var claim = URLRequest(url: URL(string:"http://127.0.0.1:4710/api/claim")!)
        claim.httpMethod = "POST"
        claim.setValue("Bearer " + (url.fragment ?? ""), forHTTPHeaderField: "Authorization")
        claim.setValue("http://127.0.0.1:4710", forHTTPHeaderField: "Origin")
        do {
            let (_, response) = try await client.data(for: claim)
            let (_, t3) = try await client.data(from: URL(string:"http://127.0.0.1:4773/")!)
            finish((response as? HTTPURLResponse)?.statusCode == 200 && (t3 as? HTTPURLResponse)?.statusCode == 200)
        } catch { finish(false) }
    }

    private func finish(_ passed: Bool) -> Never {
        tunnel.stop()
        print(passed ? "Private console and T3 passed." : "Private connection check failed.")
        exit(passed ? 0 : 1)
    }

    @objc private func reconnect() {
        tunnel.stop()
        requested = true
        tunnel.start()
    }
    @objc private func quit() { NSApplication.shared.terminate(nil) }
    func applicationWillTerminate(_ notification: Notification) { tunnel.stop() }
}

@main
struct AgentOS {
    @MainActor static func main() {
        let app = NSApplication.shared
        let delegate = AgentApp()
        app.delegate = delegate
        app.setActivationPolicy(.accessory)
        app.run()
        withExtendedLifetime(delegate) {}
    }
}
