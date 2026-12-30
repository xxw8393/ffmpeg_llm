import Cocoa
import WebKit

final class AppDelegate: NSObject, NSApplicationDelegate, NSWindowDelegate {
    var window: NSWindow?
    var web: WKWebView?

    func applicationDidFinishLaunching(_ notification: Notification) {
        let urlText = CommandLine.arguments.dropFirst().first ?? "http://127.0.0.1:8765/"
        let rect = NSRect(x: 0, y: 0, width: 1280, height: 800)
        let window = NSWindow(
            contentRect: rect,
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered,
            defer: false
        )
        window.title = "剪辑会话"
        window.isReleasedWhenClosed = false
        window.delegate = self
        window.center()
        let web = WKWebView(frame: rect)
        web.autoresizingMask = [.width, .height]
        if let url = URL(string: urlText) {
            web.load(URLRequest(url: url))
        }
        window.contentView = web
        window.makeKeyAndOrderFront(nil)
        self.window = window
        self.web = web
        NSApp.activate(ignoringOtherApps: true)
    }

    func windowWillClose(_ notification: Notification) {
        NSApp.terminate(nil)
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        true
    }
}

let app = NSApplication.shared
let delegate = AppDelegate()
app.delegate = delegate
app.setActivationPolicy(.regular)
app.run()
