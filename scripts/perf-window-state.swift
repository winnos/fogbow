// Metadata only: no window titles, command arguments or screen content.
import AppKit
import CoreGraphics
import Darwin

enum ProbeError: Error {
    case usage, sourceUnavailable
}

func state(pid: Int32, strict: Bool) throws -> [String: Any] {
    let windowInfo = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
    let front = NSWorkspace.shared.frontmostApplication
    let windows = windowInfo as? [[String: Any]]
    if strict && (front == nil || windows == nil) { throw ProbeError.sourceUnavailable }
    let windowsOnScreen = windows ?? []
    var result: [String:Any] = ["frontmost_pid": front?.processIdentifier ?? -1, "target_pid": pid]
    if let index = windowsOnScreen.firstIndex(where: { ($0[kCGWindowOwnerPID as String] as? Int32)==pid && ($0[kCGWindowLayer as String] as? Int)==0 }),
       let dictionary = windowsOnScreen[index][kCGWindowBounds as String] as? [String:Any],
       let bounds = CGRect(dictionaryRepresentation:dictionary as CFDictionary) {
        var clips: [CGRect] = []
        for window in windowsOnScreen.prefix(index) where (window[kCGWindowLayer as String] as? Int)==0 && (window[kCGWindowOwnerPID as String] as? Int32) != pid {
            if let raw = window[kCGWindowBounds as String] as? [String:Any], let rect = CGRect(dictionaryRepresentation:raw as CFDictionary) {
                let overlap=bounds.intersection(rect)
                if !overlap.isNull && !overlap.isEmpty { clips.append(overlap) }
            }
        }
        let xs=Array(Set(clips.flatMap { [$0.minX,$0.maxX] })).sorted()
        var covered:CGFloat=0
        if xs.count>1 {
            for i in 0..<(xs.count-1) {
                let spans=clips.filter { $0.minX<=xs[i] && $0.maxX>=xs[i+1] }.map { ($0.minY,$0.maxY) }.sorted { $0.0<$1.0 }
                var end:CGFloat = -.greatestFiniteMagnitude
                var height:CGFloat=0
                for span in spans { height += max(0,span.1-max(span.0,end)); end=max(end,span.1) }
                covered += (xs[i+1]-xs[i])*height
            }
        }
        result["onscreen"]=true
        result["window_id"]=windowsOnScreen[index][kCGWindowNumber as String]
        result["higher_window_bounds_overlap_percent"]=100*covered/(bounds.width*bounds.height)
    } else {
        result["onscreen"] = false
        if strict { result["higher_window_bounds_overlap_percent"] = 0 }
    }
    return result
}

func emit(_ result: [String: Any]) throws {
    let data = try JSONSerialization.data(withJSONObject: result, options: [.sortedKeys])
    FileHandle.standardOutput.write(data)
    FileHandle.standardOutput.write(Data([10]))
}

func watchState(pid: Int32) throws -> [String: Any] {
    // Use the latest event across all physical input classes, excluding lifecycle events.
    let input: [CGEventType] = [.leftMouseDown, .leftMouseUp, .rightMouseDown, .rightMouseUp,
        .mouseMoved, .leftMouseDragged, .rightMouseDragged, .keyDown, .keyUp, .flagsChanged,
        .scrollWheel, .tabletPointer, .tabletProximity, .otherMouseDown, .otherMouseUp, .otherMouseDragged]
    guard let idle = input.map({ CGEventSource.secondsSinceLastEventType(.hidSystemState, eventType: $0) }).min(),
          idle.isFinite, idle >= 0, idle < Double(UInt64.max) / 1e9
    else { throw ProbeError.sourceUnavailable }
    let target = pid == 0 ? NSWorkspace.shared.frontmostApplication?.processIdentifier : pid
    guard let target else { throw ProbeError.sourceUnavailable }
    var result = try state(pid: target, strict: true)
    result["at_ns"] = DispatchTime.now().uptimeNanoseconds
    result["hid_idle_ns"] = UInt64(idle * 1e9)
    return result
}

let args = Array(CommandLine.arguments.dropFirst())
do {
    if args == ["--preflight"] {
        try emit(watchState(pid: 0))
    } else if args.count == 3, args[0] == "--watch",
              let pid = Int32(args[1]), pid > 0, let milliseconds = Int(args[2]), milliseconds > 0 {
        while true {
            try emit(watchState(pid: pid))
            Thread.sleep(forTimeInterval: Double(milliseconds) / 1000)
        }
    } else if args.count == 1, let pid = Int32(args[0]) {
        try emit(state(pid: pid, strict: false))
    } else {
        throw ProbeError.usage
    }
} catch {
    FileHandle.standardError.write(Data("perf-window-state: \(error)\n".utf8))
    exit(1)
}
