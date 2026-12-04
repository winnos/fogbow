// Metadata only: no window titles, command arguments or screen content.
import CoreGraphics
import Darwin
import Foundation

enum ProbeError: Error {
    case usage, sourceUnavailable
}

func launchServices(_ args: [String]) throws -> String {
    let output = Pipe()
    let reader = output.fileHandleForReading
    let writer = output.fileHandleForWriting
    let path = "/usr/bin/lsappinfo"
    let arguments = ([path] + args).map { strdup($0) }
    defer { arguments.forEach { free($0) } }
    guard arguments.allSatisfy({ $0 != nil }) else { throw ProbeError.sourceUnavailable }
    var argv = arguments + [nil]

    var actions: posix_spawn_file_actions_t?
    guard posix_spawn_file_actions_init(&actions) == 0 else { throw ProbeError.sourceUnavailable }
    defer { posix_spawn_file_actions_destroy(&actions) }
    guard posix_spawn_file_actions_adddup2(&actions, writer.fileDescriptor, STDOUT_FILENO) == 0,
          posix_spawn_file_actions_addclose(&actions, writer.fileDescriptor) == 0,
          posix_spawn_file_actions_addclose(&actions, reader.fileDescriptor) == 0,
          posix_spawn_file_actions_addopen(&actions, STDERR_FILENO, "/dev/null", O_WRONLY, 0) == 0
    else { throw ProbeError.sourceUnavailable }

    var child: pid_t = 0
    guard posix_spawn(&child, path, &actions, nil, &argv, environ) == 0
    else { throw ProbeError.sourceUnavailable }
    writer.closeFile()
    let data = reader.readDataToEndOfFile()
    var status: Int32 = 0
    var waited: pid_t
    repeat {
        waited = waitpid(child, &status, 0)
    } while waited == -1 && errno == EINTR
    guard waited == child, status == 0 else { throw ProbeError.sourceUnavailable }
    return String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
}

func foreground() throws -> (pid: Int32, at: UInt64) {
    // Look up the active application in LaunchServices on every tick. A long-lived
    // NSWorkspace can retain the activation from before the watch began.
    for _ in 0..<2 {
        let at = DispatchTime.now().uptimeNanoseconds
        let front = try launchServices(["front"])
        guard front.hasPrefix("ASN:"),
              let info = try? launchServices(["info", "-only", "pid", front]),
              info.hasPrefix("\"pid\"="),
              let pid = Int32(info.dropFirst(6)), pid > 0
        else { continue }
        return (pid, at)
    }
    throw ProbeError.sourceUnavailable
}

func state(pid: Int32, front: Int32, strict: Bool) throws -> [String: Any] {
    let windowInfo = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
    let windows = windowInfo as? [[String: Any]]
    if strict && windows == nil { throw ProbeError.sourceUnavailable }
    let windowsOnScreen = windows ?? []
    var result: [String:Any] = ["frontmost_pid": front, "target_pid": pid]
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
    let (front, at) = try foreground()
    // Use the latest event across all physical input classes, excluding lifecycle events.
    let input: [CGEventType] = [.leftMouseDown, .leftMouseUp, .rightMouseDown, .rightMouseUp,
        .mouseMoved, .leftMouseDragged, .rightMouseDragged, .keyDown, .keyUp, .flagsChanged,
        .scrollWheel, .tabletPointer, .tabletProximity, .otherMouseDown, .otherMouseUp, .otherMouseDragged]
    guard let idle = input.map({ CGEventSource.secondsSinceLastEventType(.hidSystemState, eventType: $0) }).min(),
          idle.isFinite, idle >= 0, idle < Double(UInt64.max) / 1e9
    else { throw ProbeError.sourceUnavailable }
    var result = try state(pid: pid == 0 ? front : pid, front: front, strict: true)
    result["at_ns"] = at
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
            let started = DispatchTime.now().uptimeNanoseconds
            try emit(watchState(pid: pid))
            let elapsed = Double(DispatchTime.now().uptimeNanoseconds - started) / 1e9
            Thread.sleep(forTimeInterval: max(0, Double(milliseconds) / 1000 - elapsed))
        }
    } else if args.count == 1, let pid = Int32(args[0]) {
        try emit(state(pid: pid, front: (try? foreground().pid) ?? -1, strict: false))
    } else {
        throw ProbeError.usage
    }
} catch {
    FileHandle.standardError.write(Data("perf-window-state: \(error)\n".utf8))
    exit(1)
}
