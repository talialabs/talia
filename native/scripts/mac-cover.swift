// cover <pid>: a plain window of ours exactly over that process's window, for scripts/mac-trial.
// Another copy of the app does not do it: started from a script it opens behind. This one takes no
// keyboard, clicks go through it, and it hides nothing that the covered window did not.
import AppKit

guard CommandLine.arguments.count >= 2, let pid = Int32(CommandLine.arguments[1]) else { exit(2) }

func bounds() -> CGRect? {
  let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]]
  for window in list ?? [] {
    guard window[kCGWindowOwnerPID as String] as? Int32 == pid,
      window[kCGWindowLayer as String] as? Int == 0,
      let box = window[kCGWindowBounds as String] as? NSDictionary
    else { continue }
    return CGRect(dictionaryRepresentation: box)
  }
  return nil
}

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
// The window may not be there yet.
var found = bounds()
for _ in 0..<300 where found == nil {
  usleep(10_000)
  found = bounds()
}
guard let under = found else {
  print("no window of \(pid)")
  exit(1)
}
// CoreGraphics counts from the top of the first screen, AppKit from its bottom.
let top = NSScreen.screens[0].frame.maxY
let frame = NSRect(x: under.minX, y: top - under.maxY, width: under.width, height: under.height)
let cover = NSWindow(contentRect: frame, styleMask: CommandLine.arguments.count > 2 ? [.titled, .closable, .resizable] : .borderless, backing: .buffered, defer: false)
cover.level = .floating
cover.backgroundColor = .windowBackgroundColor
cover.ignoresMouseEvents = true
if CommandLine.arguments.count > 2 { cover.setFrame(frame, display: true) }
cover.orderFrontRegardless()
print("covers \(under) with \(cover.frame)"); fflush(stdout)
// Somebody may be at that Mac: it goes by itself even if nothing ends it.
DispatchQueue.main.asyncAfter(deadline: .now() + 90) { exit(0) }
app.run()
