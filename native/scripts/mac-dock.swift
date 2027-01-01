// talia's icons in the Dock, for scripts/mac-update-trial, through what macOS offers to screen readers:
//   dock tiles                 "<place> dot" or "<place> -" for each one
//   dock keep                  "Keep in Dock" of its own menu
//   dock press <pid> <seconds> a press on it so long after that process has ended; "pressed <when>", in seconds since 1970
import AppKit
import ApplicationServices

func read(_ element: AXUIElement, _ name: String) -> CFTypeRef? {
  var value: CFTypeRef?
  return AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success ? value : nil
}
func children(_ element: AXUIElement) -> [AXUIElement] { read(element, "AXChildren") as? [AXUIElement] ?? [] }
func title(_ element: AXUIElement) -> String { read(element, "AXTitle") as? String ?? "" }
func fail(_ why: String) -> Never { print(why); exit(1) }

guard let dock = NSRunningApplication.runningApplications(withBundleIdentifier: "com.apple.dock").first else { fail("no Dock runs") }
let tiles = children(AXUIElementCreateApplication(dock.processIdentifier)).flatMap(children)
  .filter { title($0) == "talia" && read($0, "AXSubrole") as? String == "AXApplicationDockItem" }
guard let first = tiles.first else { fail("talia is not in the Dock") }

func find(_ element: AXUIElement, _ depth: Int = 0) -> AXUIElement? {
  if title(element) == "Keep in Dock" { return element }
  guard depth < 6 else { return nil }
  for child in children(element) { if let found = find(child, depth + 1) { return found } }
  return nil
}

let words = CommandLine.arguments
switch words.dropFirst().first {
case "tiles":
  for tile in tiles {
    var place = CGPoint.zero
    if let value = read(tile, "AXPosition") { AXValueGetValue(value as! AXValue, .cgPoint, &place) }
    print(Int(place.x), read(tile, "AXIsApplicationRunning") as? Bool == true ? "dot" : "-")
  }
case "keep":
  AXUIElementPerformAction(first, "AXShowMenu" as CFString)
  usleep(500_000)
  guard let item = find(first) else { fail("its menu has no \"Keep in Dock\"") }
  if AXUIElementPerformAction(item, "AXPress" as CFString) != .success { fail("\"Keep in Dock\" was not pressed") }
case "press":
  guard words.count == 4, let app = pid_t(words[2]), let after = Double(words[3]) else { fail("press <pid> <seconds>") }
  while kill(app, 0) == 0 { usleep(10_000) }
  usleep(UInt32(after * 1_000_000))
  let at = Date().timeIntervalSince1970
  if AXUIElementPerformAction(first, "AXPress" as CFString) != .success { fail("it was not pressed") }
  print(String(format: "pressed %.6f", at))
default: fail("tiles, keep or press")
}
