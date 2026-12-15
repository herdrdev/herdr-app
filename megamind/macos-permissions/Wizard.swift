import SwiftUI

@main
@MainActor
final class Wizard: NSObject, NSApplicationDelegate, NSWindowDelegate {
    private let host = getppid()
    private let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 600, height: 600),
                                  styleMask: [.titled, .closable, .fullSizeContentView], backing: .buffered, defer: false)
    private var client = Client.desktop
    private var bundle: URL?
    private var access: Access?
    private var message: String?
    private var pending: Permission?
    private var guide: GuidePanel?
    private var checking = false
    private var lastCheck = Date.distantPast

    static func main() {
        if CommandLine.arguments.dropFirst() == ["--status"] {
            print("Accessibility: \(AXIsProcessTrusted() ? "granted" : "not granted")")
            print("Screen Recording: \(CGPreflightScreenCaptureAccess() ? "granted" : "not granted")")
            return
        }
        guard Bundle.main.bundleIdentifier == "br.com.ogtecnologia.megamind" else { exit(1) }
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        let delegate = Wizard()
        app.delegate = delegate
        withExtendedLifetime(delegate) { app.run() }
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        window.delegate = self
        window.isReleasedWhenClosed = false
        window.title = "Megamind — Mac permissions"
        window.titleVisibility = .hidden
        window.titlebarAppearsTransparent = true
        window.appearance = NSAppearance(named: .darkAqua)
        window.isMovableByWindowBackground = true
        window.center()
        show(.desktop)
        Timer.scheduledTimer(withTimeInterval: 0.3, repeats: true) { _ in
            Task { @MainActor in self.tick() }
        }
    }

    func windowWillClose(_ notification: Notification) { NSApp.terminate(nil) }

    func windowDidBecomeKey(_ notification: Notification) {
        dismissGuide()
        check()
    }

    private func show(_ step: Client) {
        client = step
        bundle = step.bundle
        access = nil
        message = nil
        render()
        bringBack()
        check()
    }

    private func render() {
        let view = PermissionsView(client: client, access: access, missing: bundle == nil, message: message,
                                   allow: open, back: { self.client == .desktop ? self.window.close() : self.show(.desktop) },
                                   next: { self.client == .agent ? self.window.close() : self.show(.agent) },
                                   retry: { self.show(self.client) })
        window.contentView = NSHostingView(rootView: view.ignoresSafeArea())
    }

    private func open(_ permission: Permission) {
        guard let bundle, NSWorkspace.shared.open(permission.settings) else {
            message = "Couldn’t open System Settings. Open Privacy & Security → \(permission.title)."
            render()
            return
        }
        guide?.close()
        pending = permission
        guide = GuidePanel(bundle: bundle, permission: permission, back: bringBack)
    }

    private func dismissGuide() {
        guide?.close()
        guide = nil
        pending = nil
    }

    private func bringBack() {
        dismissGuide()
        NSApp.activate(ignoringOtherApps: true)
        window.makeKeyAndOrderFront(nil)
    }

    private func tick() {
        if getppid() != host { NSApp.terminate(nil); return }
        guide?.followSettings()
        if guide?.isVisible == true && Date().timeIntervalSince(lastCheck) > 1 { check() }
    }

    private func check() {
        guard !checking, let bundle else { return }
        checking = true
        let step = client
        DispatchQueue.global(qos: .userInitiated).async {
            let result = Access.check(step, bundle: bundle)
            DispatchQueue.main.async {
                self.checking = false
                guard self.client == step, self.bundle == bundle else { self.check(); return }
                self.lastCheck = Date()
                let error = result == nil ? "Couldn’t verify access. Check the switches in System Settings." : nil
                if self.access != result || self.message != error {
                    self.access = result
                    self.message = error
                    self.render()
                }
                if let pending = self.pending, result?.allows(pending) == true, self.guide?.isVisible == true {
                    self.guide?.followSettings()
                    if self.guide?.isVisible == true { self.bringBack() }
                }
            }
        }
    }
}
