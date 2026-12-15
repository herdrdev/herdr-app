import SwiftUI

// Compile without Wizard.swift. Renders offscreen; never prompts for or changes a permission.
@main
struct Check {
    @MainActor static func main() throws {
        let granted = Access(control: true, screen: true)
        let partial = Access(control: true, screen: false)
        precondition(Access.parse("Accessibility:    ✅ granted\r\nScreen Recording: ❌ not granted") == partial)
        precondition(Access.parse("Accessibility: granted\nScreen Recording: granted") == granted)
        precondition(Access.parse("Accessibility: ❌\nScreen Recording: denied") == Access())
        precondition(Access.parse("Accessibility: granted") == nil)
        precondition(Access.parse("Accessibility: unknown\nScreen Recording: granted") == nil)
        precondition(partial.allows(.control) && !partial.allows(.screen) && !partial.complete)
        precondition(granted.complete)
        precondition(Permission.control.settings.query == "Privacy_Accessibility")
        precondition(Permission.screen.settings.query == "Privacy_ScreenCapture")
        let driver = URL(fileURLWithPath: CommandLine.arguments[3])
        precondition(Access.check(.agent, bundle: driver) == partial)
        let output = URL(fileURLWithPath: CommandLine.arguments[1])
        let bundle = URL(fileURLWithPath: CommandLine.arguments[2])
        _ = NSApplication.shared
        func save(_ view: some View, _ name: String) throws {
            let host = NSHostingView(rootView: view)
            host.frame.size = host.fittingSize
            let window = NSWindow(contentRect: host.bounds, styleMask: .borderless, backing: .buffered, defer: false)
            window.backgroundColor = .clear
            window.contentView = host
            host.layoutSubtreeIfNeeded()
            if name == "drag" {
                // hitTest takes the parent’s (unflipped window) coordinates.
                let target = host.hitTest(NSPoint(x: host.bounds.midX, y: 40)) as? AppDrag
                precondition(target?.url == bundle, "The app row must accept native file drags")
            }
            let bitmap = host.bitmapImageRepForCachingDisplay(in: host.bounds)!
            host.cacheDisplay(in: host.bounds, to: bitmap)
            try bitmap.representation(using: .png, properties: [:])!.write(to: output.appendingPathComponent(name + ".png"))
        }
        for (step, access, missing, name) in [(Client.desktop, partial, false, "desktop"), (.agent, granted, false, "agent"), (.agent, Access(), true, "missing")] {
            try save(PermissionsView(client: step, access: access, missing: missing, message: nil,
                                     allow: { _ in }, back: {}, next: {}, retry: {}), name)
        }
        try save(DragGuide(bundle: bundle, permission: .screen, back: {}), "drag")
    }
}
