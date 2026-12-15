import AppKit

// macOS grants access to a bundle, not to a Megamind account or an agent session.
enum Client {
    case desktop, agent

    var name: String { self == .desktop ? "Megamind" : "Agent" }

    var bundle: URL? {
        if self == .desktop { return Bundle.main.bundleURL }
        let home = FileManager.default.homeDirectoryForCurrentUser
        let cli = home.appendingPathComponent(".local/bin/cua-driver").resolvingSymlinksInPath()
        let candidates = [cli.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent(),
                          URL(fileURLWithPath: "/Applications/CuaDriver.app"),
                          home.appendingPathComponent("Applications/CuaDriver.app")]
        return candidates.first { url in
            guard url.pathExtension == "app", let bundle = Bundle(url: url),
                  bundle.bundleIdentifier == "com.trycua.driver", let exe = bundle.executableURL,
                  exe.lastPathComponent == "cua-driver" else { return false }
            return FileManager.default.isExecutableFile(atPath: exe.path)
        }
    }
}

enum Permission: CaseIterable {
    case control, screen

    var title: String {
        if self == .screen { return "Screen Recording" }
        if #available(macOS 27, *) { return "Device Control and Data Access" }
        return "Accessibility"
    }

    var settings: URL {
        let pane = self == .screen ? "ScreenCapture" : "Accessibility"
        return URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_\(pane)")!
    }
}

struct Access: Equatable {
    var control = false
    var screen = false
    var complete: Bool { control && screen }
    func allows(_ permission: Permission) -> Bool { permission == .control ? control : screen }

    // `cua-driver permissions status` is read-only. Never infer a grant from a drop.
    static func parse(_ output: String) -> Access? {
        func status(_ key: String) -> Bool? {
            for line in output.split(whereSeparator: \.isNewline) {
                let pair = line.split(separator: ":", maxSplits: 1).map { $0.trimmingCharacters(in: .whitespaces) }
                guard pair.count == 2, pair[0] == key else { continue }
                switch pair[1].lowercased() {
                case "granted", "✅ granted": return true
                case "not granted", "denied", "❌", "❌ not granted", "❌ denied": return false
                default: return nil
                }
            }
            return nil
        }
        guard let control = status("Accessibility"), let screen = status("Screen Recording") else { return nil }
        return Access(control: control, screen: screen)
    }

    static func check(_ client: Client, bundle: URL) -> Access? {
        // A fresh child avoids the stale Screen Recording preflight cache after a grant.
        let process = Process()
        process.executableURL = client == .desktop ? Bundle.main.executableURL : Bundle(url: bundle)?.executableURL
        process.arguments = client == .desktop ? ["--status"] : ["permissions", "status"]
        let output = Pipe()
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice
        do { try process.run() } catch { return nil }
        DispatchQueue.global().asyncAfter(deadline: .now() + 10) {
            if process.isRunning { process.terminate() }
        }
        let data = output.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        guard process.terminationStatus == 0 else { return nil }
        return parse(String(decoding: data, as: UTF8.self))
    }
}
