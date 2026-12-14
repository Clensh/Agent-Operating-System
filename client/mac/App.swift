import AppKit

@MainActor
final class AgentApp: NSObject, NSApplicationDelegate {
    private let tunnel = Tunnel()
    private var item: NSStatusItem!
    private let state = NSMenuItem(title: "Connecting…", action: nil, keyEquivalent: "")
    private var requested: Destination? = CommandLine.arguments.contains("--menu-only") ? nil : .console
    private var opening = false
    private let check = CommandLine.arguments.contains("--check")

    func applicationDidFinishLaunching(_ notification: Notification) {
        item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        let symbol = Bundle.main.url(forResource: "Mark", withExtension: "svg")
            .flatMap(NSImage.init(contentsOf:)) ?? NSImage(systemSymbolName: "server.rack", accessibilityDescription: nil)
        symbol?.isTemplate = true
        symbol?.size = NSSize(width: 19, height: 19)
        symbol?.accessibilityDescription = "Agent OS"
        item.button?.image = symbol
        item.button?.toolTip = "Agent OS"
        let menu = NSMenu()
        menu.addItem(state)
        menu.addItem(.separator())
        func add(_ title: String, _ symbol: String, _ action: Selector, _ key: String) {
            let item = menu.addItem(withTitle: title, action: action, keyEquivalent: key)
            item.image = NSImage(systemSymbolName: symbol, accessibilityDescription: nil)
            item.target = self
        }
        add("Open Agent OS", "square.grid.2x2", #selector(openConsole), "o")
        add("Open Desktop", "desktopcomputer", #selector(openDesktop), "d")
        add("Open T3 Code", "terminal", #selector(openT3), "t")
        menu.addItem(.separator())
        add("Reconnect", "arrow.clockwise", #selector(reconnect), "r")
        add("Disconnect and Quit", "power", #selector(quit), "q")
        item.menu = menu
        tunnel.changed = { [weak self] text in
            self?.state.title = text
            self?.item.button?.toolTip = "Agent OS · " + text
        }
        tunnel.connected = { [weak self] in
            guard let self, let target = self.requested else { return }
            self.open(target)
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

    @objc private func openConsole() { open(.console) }
    @objc private func openDesktop() { open(.desktop) }
    @objc private func openT3() { open(.t3) }

    private func open(_ destination: Destination) {
        guard !opening else { return }
        guard tunnel.ready else { requested = destination; tunnel.start(); return }
        opening = true
        requested = nil
        Task {
            defer { opening = false }
            guard let url = await tunnel.link(to: destination) else {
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
        requested = .console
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
