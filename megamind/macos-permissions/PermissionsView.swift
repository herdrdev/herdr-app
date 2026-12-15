import SwiftUI

private let blue = Color(red: 0.03, green: 0.49, blue: 1)
private let card = Color(red: 0.15, green: 0.16, blue: 0.17)
private let muted = Color.white.opacity(0.6)

struct Back: View {
    let action: () -> Void
    var body: some View {
        Button(action: action) {
            Image(systemName: "chevron.left").font(.system(size: 13, weight: .regular))
                .frame(width: 28, height: 28).background(.white.opacity(0.08), in: Circle())
        }.buttonStyle(.plain).accessibilityLabel("Back").keyboardShortcut(.cancelAction)
    }
}

struct PermissionsView: View {
    let client: Client
    let access: Access?
    let missing: Bool
    let message: String?
    let allow: (Permission) -> Void
    let back: () -> Void
    let next: () -> Void
    let retry: () -> Void

    private var ready: Bool { access?.complete == true }
    private var name: String { client.name }

    var body: some View {
        VStack(spacing: 0) {
            Image(nsImage: NSWorkspace.shared.icon(forFile: "/System/Applications/System Settings.app"))
                .resizable().frame(width: 68, height: 68).padding(.top, 40)
            Text("\(name) works with macOS").font(.system(size: 26, weight: .bold)).padding(.top, 7)
            Text(client == .desktop ? "Allow both in System Settings to use your Mac with Megamind." : "Allow both for CuaDriver, the app Agent uses to work with your Mac.")
                .padding(.top, 7)
            VStack(spacing: 14) {
                ForEach(Permission.allCases, id: \.self) { row($0) }
            }.padding(.top, 34)
            if missing {
                Text("CuaDriver not found. With Agent installed, run this in a terminal:").padding(.top, 24)
                Text("agent deps --install").font(.system(.body, design: .monospaced)).textSelection(.enabled).padding(.vertical, 8)
                Button("Check again", action: retry)
            } else if let message {
                Text(message).foregroundStyle(muted).padding(.top, 20)
                Button("Check again", action: retry).padding(.top, 6)
            }
            Spacer()
            HStack(spacing: 16) {
                Back(action: back)
                Spacer()
                if !ready {
                    Button(client == .desktop ? "Skip to Agent" : "Not now", action: next)
                        .buttonStyle(.plain).foregroundStyle(muted)
                }
                Button(action: next) {
                    Text("Continue").padding(.horizontal, 13).frame(height: 28)
                        .background(ready ? blue : .white.opacity(0.05), in: Capsule())
                }.buttonStyle(.plain).disabled(!ready).keyboardShortcut(.defaultAction)
            }.padding(12)
        }
        .frame(width: 600, height: 600).font(.system(size: 13, weight: .regular))
        .foregroundStyle(.white).background(Color(white: 0.145)).environment(\.colorScheme, .dark)
    }

    private func row(_ permission: Permission) -> some View {
        let control = permission == .control
        return HStack(spacing: 0) {
            if control {
                Image(systemName: "folder.badge.gearshape").font(.system(size: 21, weight: .semibold))
                    .frame(width: 39, height: 39).background(LinearGradient(colors: [Color(red: 0, green: 0.6, blue: 1), blue], startPoint: .top, endPoint: .bottom), in: RoundedRectangle(cornerRadius: 10))
            } else {
                ZStack {
                    Image(systemName: "viewfinder").resizable().foregroundStyle(muted)
                    Image(systemName: "camera.fill").font(.system(size: 21))
                        .foregroundStyle(LinearGradient(colors: [.white, .gray], startPoint: .top, endPoint: .bottom))
                    Circle().fill(.yellow).frame(width: 2.5, height: 2.5).offset(x: 8, y: -4)
                }.frame(width: 39, height: 39)
            }
            VStack(alignment: .leading, spacing: 3) {
                Text(permission.title).font(.system(size: 16, weight: .semibold))
                Text(control ? "Let \(name) click and type when you ask." : "Let \(name) see your screen while it works.")
                    .foregroundStyle(muted)
            }.padding(.leading, 25)
            Spacer()
            if access?.allows(permission) == true {
                HStack(spacing: 5) {
                    Text("Done")
                    Image(systemName: "checkmark").font(.system(size: 11, weight: .medium))
                }.padding(.trailing, 7)
            } else {
                Button { allow(permission) } label: {
                    Text("Allow").padding(.horizontal, 12).frame(height: 24).background(blue, in: Capsule())
                }.buttonStyle(.plain).disabled(missing || (access == nil && message == nil))
                    .accessibilityLabel("Allow \(permission.title) for \(name)")
            }
        }
        .padding(.horizontal, 20).frame(width: 500, height: 80)
        .background(card, in: RoundedRectangle(cornerRadius: 24))
        .overlay(RoundedRectangle(cornerRadius: 24).strokeBorder(.white.opacity(0.08)))
        .shadow(color: .black.opacity(0.24), radius: 12, y: 2)
    }
}
