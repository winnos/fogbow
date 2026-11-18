// Metadata only: no window titles, command arguments or screen content.
import AppKit
import CoreGraphics
let pid = Int32(CommandLine.arguments[1])!
let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String:Any]] ?? []
let front = NSWorkspace.shared.frontmostApplication
var result: [String:Any] = ["frontmost_pid": front?.processIdentifier ?? -1, "target_pid": pid]
if let index = windows.firstIndex(where: { ($0[kCGWindowOwnerPID as String] as? Int32)==pid && ($0[kCGWindowLayer as String] as? Int)==0 }),
   let dictionary = windows[index][kCGWindowBounds as String] as? [String:Any],
   let bounds = CGRect(dictionaryRepresentation:dictionary as CFDictionary) {
    var clips: [CGRect] = []
    for window in windows.prefix(index) where (window[kCGWindowLayer as String] as? Int)==0 && (window[kCGWindowOwnerPID as String] as? Int32) != pid {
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
    result["window_id"]=windows[index][kCGWindowNumber as String]
    result["higher_window_bounds_overlap_percent"]=100*covered/(bounds.width*bounds.height)
} else { result["onscreen"]=false }
let data=try JSONSerialization.data(withJSONObject:result,options:[.sortedKeys])
print(String(data:data,encoding:.utf8)!)
