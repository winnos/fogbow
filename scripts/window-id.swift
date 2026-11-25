import CoreGraphics
import Foundation

let pid = Int(CommandLine.arguments.last!)!
let all = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
let windows = all.filter {
    ($0[kCGWindowOwnerPID as String] as? Int) == pid && ($0[kCGWindowLayer as String] as? Int) == 0
}
guard windows.count == 1, let id = windows[0][kCGWindowNumber as String] as? Int else {
    fputs("Expected one on-screen application window for pid \(pid), found \(windows.count)\n", stderr)
    exit(1)
}
if CommandLine.arguments.contains("--bounds") {
    guard let bounds = windows[0][kCGWindowBounds as String] as? [String: Any] else {
        fputs("Missing owned-window bounds for pid \(pid)\n", stderr)
        exit(1)
    }
    let data = try JSONSerialization.data(withJSONObject: ["pid": pid, "window": id, "bounds": bounds], options: [.sortedKeys])
    print(String(decoding: data, as: UTF8.self))
} else {
    print(id)
}
