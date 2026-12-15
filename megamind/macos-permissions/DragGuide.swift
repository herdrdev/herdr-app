import SwiftUI

// System Settings accepts a file URL on the pasteboard, not the app's icon or a path string.
final class AppDrag: NSView, NSDraggingSource {
    let url: URL
    init(_ url: URL) { self.url = url; super.init(frame: .zero) }
    required init?(coder: NSCoder) { nil }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override func mouseDown(with event: NSEvent) {}
    override func mouseDragged(with event: NSEvent) {
        let item = NSDraggingItem(pasteboardWriter: url as NSURL)
        let point = convert(event.locationInWindow, from: nil)
        let rect = NSRect(x: point.x - 16, y: point.y - 16, width: 32, height: 32)
        item.setDraggingFrame(rect, contents: NSWorkspace.shared.icon(forFile: url.path))
        beginDraggingSession(with: [item], event: event, source: self)
    }
    func draggingSession(_ session: NSDraggingSession, sourceOperationMaskFor context: NSDraggingContext) -> NSDragOperation {
        .copy
    }
}

private struct DragSource: NSViewRepresentable {
    let url: URL
    func makeNSView(context: Context) -> AppDrag { AppDrag(url) }
    func updateNSView(_ nsView: AppDrag, context: Context) {}
}

private struct Arrow: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        path.addLines([CGPoint(x: 13, y: 1), CGPoint(x: 1, y: 14), CGPoint(x: 8, y: 14),
                       CGPoint(x: 8, y: 28), CGPoint(x: 18, y: 28), CGPoint(x: 18, y: 14),
                       CGPoint(x: 25, y: 14)])
        path.closeSubpath()
        return path
    }
}

struct DragGuide: View {
    let bundle: URL
    let permission: Permission
    let back: () -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var bounce = false

    var body: some View {
        let name = bundle.deletingPathExtension().lastPathComponent
        let suffix = permission == .screen ? " to the list above to allow screenshots" : " into the list above"
        HStack(alignment: .bottom, spacing: 16) {
            Back(action: back).padding(.bottom, 7)
            VStack(spacing: 0) {
                HStack(spacing: 8) {
                    Arrow().fill(Color(red: 0.03, green: 0.49, blue: 1))
                        .overlay(Arrow().stroke(.white, style: StrokeStyle(lineWidth: 2, lineJoin: .round)))
                        .frame(width: 26, height: 30).padding(.leading, 6)
                        .offset(y: bounce ? -17 : -4)
                        .onAppear {
                            if !reduceMotion {
                                withAnimation(.easeInOut(duration: 0.72).repeatForever()) { bounce = true }
                            }
                        }
                    Text("Drag \(Text(name).foregroundColor(.white))\(suffix)")
                        .foregroundStyle(.white.opacity(0.6)).lineLimit(1).minimumScaleFactor(0.85)
                    Spacer(minLength: 0)
                }.frame(height: 40)
                HStack(spacing: 6) {
                    Image(nsImage: NSWorkspace.shared.icon(forFile: bundle.path)).resizable().frame(width: 30, height: 30)
                    Text(name)
                    Spacer()
                }
                .padding(.horizontal, 6).frame(height: 42)
                .background(.black.opacity(0.05), in: RoundedRectangle(cornerRadius: 7))
                .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(.white.opacity(0.09)))
                .overlay(DragSource(url: bundle)).help("If \(name) is already listed, turn on its switch.")
            }
        }
        .font(.system(size: 13, weight: .medium)).foregroundStyle(.white)
        .padding(.leading, 18).padding(.trailing, 10).padding(.bottom, 20).padding(.top, 8)
        .frame(width: 531, height: 110)
        .background(Color(red: 0.15, green: 0.165, blue: 0.18), in: RoundedRectangle(cornerRadius: 18))
        .overlay(RoundedRectangle(cornerRadius: 18).strokeBorder(.white.opacity(0.1)))
        .padding(.top, 16).environment(\.colorScheme, .dark)
    }
}

final class GuidePanel: NSPanel {
    init(bundle: URL, permission: Permission, back: @escaping () -> Void) {
        super.init(contentRect: NSRect(x: 0, y: 0, width: 531, height: 126),
                   styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        isOpaque = false
        backgroundColor = .clear
        isReleasedWhenClosed = false
        isMovable = false
        hidesOnDeactivate = false
        level = .floating
        collectionBehavior = [.moveToActiveSpace, .fullScreenAuxiliary]
        contentView = NSHostingView(rootView: DragGuide(bundle: bundle, permission: permission, back: back))
    }

    // Only use public window geometry. No AX access or screenshot is needed to align the guide.
    private func settingsBounds(pid: pid_t) -> CGRect? {
        let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]]
        for window in windows ?? [] where window[kCGWindowOwnerPID as String] as? pid_t == pid {
            guard window[kCGWindowLayer as String] as? Int == 0,
                  let raw = window[kCGWindowBounds as String] as? NSDictionary,
                  let rect = CGRect(dictionaryRepresentation: raw), rect.width > 450, rect.height > 300 else { continue }
            return CGRect(x: rect.minX, y: (NSScreen.screens.first?.frame.height ?? 0) - rect.maxY,
                          width: rect.width, height: rect.height)
        }
        return nil
    }

    func followSettings() {
        guard let front = NSWorkspace.shared.frontmostApplication,
              ["com.apple.systempreferences", "com.apple.SystemSettings"].contains(front.bundleIdentifier ?? "") else {
            if isVisible { orderOut(nil) }
            return
        }
        let bounds = settingsBounds(pid: front.processIdentifier)
        let screen = NSScreen.screens.first { $0.frame.contains(bounds.map { NSPoint(x: $0.midX, y: $0.midY) } ?? NSEvent.mouseLocation) }
        guard let visible = (screen ?? NSScreen.main)?.visibleFrame else { return }
        let x = (bounds?.maxX ?? visible.midX + frame.width / 2) - frame.width
        let y = (bounds?.minY ?? visible.minY) + 4
        setFrameOrigin(NSPoint(x: max(visible.minX, min(x, visible.maxX - frame.width)),
                               y: max(visible.minY, min(y, visible.maxY - frame.height))))
        if !isVisible { orderFrontRegardless() }
    }
}
