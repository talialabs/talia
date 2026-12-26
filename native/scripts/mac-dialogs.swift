// `ax second <pid>` is a right press in the middle of the window. `ax rtf <first> <bold>` puts
// "<first> <bold> words" on the clipboard as RTF and nothing else.
// What scripts/mac-dialogs reads and presses, through what macOS offers to screen readers:
//   ax trusted | tree <pid> | press <pid> <label, or its beginning and *> [last] | wait <pid> <text> <seconds>
//   ax panel <pid> <seconds> | key <code> [cmd] [shift] [ctrl] | type <text>
//   ax close <pid>, the red button | windows <pid>, how many are on the screen
//   ax full <pid>, whether a window of it is in full screen
import ApplicationServices
import Foundation
import AppKit

let words = Array(CommandLine.arguments.dropFirst())
func fail(_ why: String) -> Never { FileHandle.standardError.write(Data((why + "\n").utf8)); exit(1) }

func read(_ element: AXUIElement, _ name: String) -> CFTypeRef? {
  var value: CFTypeRef?
  return AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success ? value : nil
}
func text(_ element: AXUIElement, _ name: String) -> String { read(element, name) as? String ?? "" }

struct Found { let element: AXUIElement; let depth: Int; let role: String; let names: [String] }

func all(_ pid: pid_t) -> [Found] {
  let app = AXUIElementCreateApplication(pid)
  AXUIElementSetMessagingTimeout(app, 5)
  var found: [Found] = []
  func walk(_ element: AXUIElement, _ depth: Int) {
    guard depth < 80, found.count < 20000 else { return }
    let role = text(element, "AXRole")
    let names = ["AXTitle", "AXDescription", "AXValue", "AXIdentifier", "AXSubrole"].map { text(element, $0) }
    found.append(Found(element: element, depth: depth, role: role, names: names))
    if role == "AXMenuBar" { return }
    for child in read(element, "AXChildren") as? [AXUIElement] ?? [] { walk(child, depth + 1) }
  }
  walk(app, 0)
  return found
}

func isPanel(_ one: Found) -> Bool {
  one.role == "AXSheet" || ["open-panel", "save-panel"].contains(one.names[3])
}

func until(_ seconds: Double, _ done: () -> Bool) -> Bool {
  let end = Date().addingTimeInterval(seconds)
  while true {
    if done() { return true }
    if Date() >= end { return false }
    usleep(300_000)
  }
}

func post(_ event: CGEvent?) { event?.post(tap: .cghidEventTap); usleep(30_000) }

func frame(_ element: AXUIElement) -> CGRect? {
  guard let place = read(element, "AXPosition"), let size = read(element, "AXSize") else { return nil }
  var frame = CGRect.zero
  AXValueGetValue(place as! AXValue, .cgPoint, &frame.origin)
  AXValueGetValue(size as! AXValue, .cgSize, &frame.size)
  return frame.width > 0 ? frame : nil
}
func middle(_ element: AXUIElement) -> CGPoint? { frame(element).map { CGPoint(x: $0.midX, y: $0.midY) } }

// The innermost part that scrolls, or the window, which holds the element and does not show this
// point; none when it can be seen. (What macOS answers for the element at a point leaves out the
// app's open menus.)
func hiding(_ element: AXUIElement, _ point: CGPoint) -> CGRect? {
  var at = read(element, "AXParent")
  while let one = at {
    let holder = one as! AXUIElement
    if ["AXScrollArea", "AXWindow"].contains(text(holder, "AXRole")), let frame = frame(holder), !frame.insetBy(dx: 0, dy: 8).contains(point) { return frame }
    at = read(holder, "AXParent")
  }
  return nil
}

// As a person presses it: with the mouse, after turning the wheel until it can be seen.
func click(_ pid: pid_t, _ find: () -> AXUIElement?) -> Bool {
  var pages = 0
  while pages < 24, let element = find(), let point = middle(element) {
    guard let list = hiding(element, point) else {
      for kind in [CGEventType.mouseMoved, .leftMouseDown, .leftMouseUp] {
        post(CGEvent(mouseEventSource: nil, mouseType: kind, mouseCursorPosition: point, mouseButton: .left))
      }
      return true
    }
    let over = CGPoint(x: list.midX, y: list.midY)
    post(CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: over, mouseButton: .left))
    post(CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1, wheel1: point.y > over.y ? -120 : 120, wheel2: 0, wheel3: 0))
    usleep(500_000)
    pages += 1
  }
  return false
}

guard let command = words.first else { fail("ax <command>") }
func process() -> pid_t { words.count > 1 ? pid_t(words[1]) ?? 0 : 0 }
switch command {
case "trusted":
  print("may read and press: \(AXIsProcessTrusted()), may send keys: \(CGPreflightPostEventAccess())")
case "tree":
  for one in all(process()) {
    print(String(repeating: " ", count: one.depth) + one.role + " " + one.names.filter { !$0.isEmpty }.joined(separator: " | ").replacingOccurrences(of: "\n", with: "⏎"))
  }
case "press":
  let label = words[2]
  func find() -> AXUIElement? {
    let same = { (name: String) in label.hasSuffix("*") ? name.hasPrefix(String(label.dropLast())) : name == label }
    let matching = all(process()).filter { same($0.names[0]) || same($0.names[1]) }
    let pressable = matching.filter { ["AXButton", "AXCheckBox", "AXMenuItem", "AXLink", "AXRadioButton", "AXPopUpButton", "AXMenuButton", "AXTab"].contains($0.role) }
    let list = pressable.isEmpty ? matching : pressable
    return (words.last == "last" ? list.last : list.first)?.element
  }
  if !until(6, { find() != nil }) { fail("nothing to press is called \(label)") }
  if !click(process(), find) { fail("it cannot be reached with the mouse: \(label)") }
case "second":
  guard let window = all(process()).first(where: { $0.role == "AXWindow" }), let point = middle(window.element) else { fail("no window") }
  for kind in [CGEventType.mouseMoved, .rightMouseDown, .rightMouseUp] {
    post(CGEvent(mouseEventSource: nil, mouseType: kind, mouseCursorPosition: point, mouseButton: kind == .mouseMoved ? .left : .right))
  }
case "wait":
  if !until(Double(words[3]) ?? 0, { all(process()).contains { one in one.names.contains { $0.contains(words[2]) } } }) { fail("not there: \(words[2])") }
case "panel":
  if !until(Double(words[2]) ?? 0, { all(process()).contains(where: isPanel) }) { fail("no dialog") }
case "close":
  func red() -> AXUIElement? { all(process()).first { $0.names[4] == "AXCloseButton" }?.element }
  func mouse(_ kind: CGEventType, _ point: CGPoint) {
    post(CGEvent(mouseEventSource: nil, mouseType: kind, mouseCursorPosition: point, mouseButton: .left))
  }
  // In full screen the bar with the button is there only while the mouse is at the top.
  if all(process()).contains(where: { read($0.element, "AXFullScreen") as? Bool == true }) {
    for y in [200, 100, 50, 20, 5, 1, 0] { mouse(.mouseMoved, CGPoint(x: 300, y: y)); usleep(50_000) }
    // The bar slides in.
    sleep(2)
    // Where it is on GitHub's Mac, under the menu bar. The bar is a window of its own, which the
    // app's list of windows leaves out: Dec 25, on macOS 15.
    let place = CGPoint(x: 14, y: 38)
    for one in CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? [] {
      guard let bounds = one["kCGWindowBounds"] as? NSDictionary, let frame = CGRect(dictionaryRepresentation: bounds as CFDictionary), frame.contains(place) else { continue }
      print("        window there: \(one["kCGWindowOwnerName"] ?? "?"), layer \(one["kCGWindowLayer"] ?? "?"), \(frame)")
    }
    var under: AXUIElement?
    let said = AXUIElementCopyElementAtPosition(AXUIElementCreateSystemWide(), Float(place.x), Float(place.y), &under)
    if let one = under {
      let names = ["AXRole", "AXSubrole", "AXTitle", "AXDescription"].map { text(one, $0) }
      print("        under the place: \(names.joined(separator: " | "))")
    } else { print("        under the place: nothing (\(said.rawValue))") }
    let ofWindow = all(process()).filter { $0.role == "AXWindow" }.compactMap { read($0.element, "AXCloseButton") }.map { $0 as! AXUIElement }.first
    let ways: [(String, AXUIElement?)] = [
      ("in the tree", red()), ("named by the window", ofWindow),
      ("under the place", under.flatMap { text($0, "AXSubrole") == "AXCloseButton" ? $0 : nil }),
    ]
    var point = place, how = "no button was found, so at the place itself"
    for (name, button) in ways {
      let at = button.flatMap(middle)
      let told = at.map { "\(Int($0.x)), \(Int($0.y))" } ?? "none"
      print("        red button \(name): \(told)")
      // One that is told somewhere else is not the one in the bar.
      if let at, point == place, abs(at.x - place.x) < 12, abs(at.y - place.y) < 12 { point = at; how = "the button \(name)" }
    }
    for kind in [CGEventType.mouseMoved, .leftMouseDown, .leftMouseUp] { mouse(kind, point); usleep(100_000) }
    print("        pressed with the mouse at \(Int(point.x)), \(Int(point.y)): \(how)")
    exit(0)
  }
  if !until(6, { red() != nil }) { fail("the window has no red button") }
  if let button = red() {
    let said = AXUIElementPerformAction(button, "AXPress" as CFString)
    // An app that ends at the press gives no answer.
    if said != .success && said != .cannotComplete { fail("the red button takes no press: \(said.rawValue)") }
  }
case "full":
  let full = all(process()).contains { read($0.element, "AXFullScreen") as? Bool == true }
  print(full ? "yes" : "no")
case "windows":
  let seen = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
  print(seen.filter { $0["kCGWindowOwnerPID"] as? Int == Int(process()) && $0["kCGWindowLayer"] as? Int == 0 }.count)
case "key":
  var flags = CGEventFlags()
  if words.contains("cmd") { flags.insert(.maskCommand) }
  if words.contains("shift") { flags.insert(.maskShift) }
  if words.contains("ctrl") { flags.insert(.maskControl) }
  for down in [true, false] {
    let event = CGEvent(keyboardEventSource: nil, virtualKey: CGKeyCode(words[1]) ?? 0, keyDown: down)
    event?.flags = flags
    post(event)
  }
case "type":
  for unit in words[1].utf16 {
    var one = unit
    for down in [true, false] {
      let event = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: down)
      event?.flags = []
      event?.keyboardSetUnicodeString(stringLength: 1, unicodeString: &one)
      post(event)
    }
  }
case "rtf":
  let board = NSPasteboard.general
  board.clearContents()
  let rtf = "{\\rtf1\\ansi \(words[1]) {\\b \(words[2])} words}"
  if !board.setData(Data(rtf.utf8), forType: .rtf) { fail("the clipboard took nothing") }
default: fail("unknown: \(command)")
}
