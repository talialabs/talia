// What scripts/mac-dialogs reads and presses, through what macOS offers to screen readers:
//   ax trusted | tree <pid> | press <pid> <label> [last] | wait <pid> <text> <seconds>
//   ax panel <pid> <seconds> | key <code> [cmd] [shift] | type <text>
import ApplicationServices
import Foundation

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

func click(_ element: AXUIElement) -> Bool {
  guard let where_ = read(element, "AXPosition"), let size = read(element, "AXSize") else { return false }
  var origin = CGPoint.zero, extent = CGSize.zero
  AXValueGetValue(where_ as! AXValue, .cgPoint, &origin)
  AXValueGetValue(size as! AXValue, .cgSize, &extent)
  guard extent.width > 0 else { return false }
  let middle = CGPoint(x: origin.x + extent.width / 2, y: origin.y + extent.height / 2)
  for kind in [CGEventType.mouseMoved, .leftMouseDown, .leftMouseUp] {
    post(CGEvent(mouseEventSource: nil, mouseType: kind, mouseCursorPosition: middle, mouseButton: .left))
  }
  return true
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
  var done = false
  _ = until(6) {
    let matching = all(process()).filter { $0.names[0] == label || $0.names[1] == label }
    let pressable = matching.filter { ["AXButton", "AXMenuItem", "AXLink", "AXRadioButton", "AXPopUpButton", "AXMenuButton", "AXTab"].contains($0.role) }
    let list = pressable.isEmpty ? matching : pressable
    guard let one = words.last == "last" ? list.last : list.first else { return false }
    // As a person does it: with the mouse, so that what is covered is not pressed.
    done = click(one.element) || AXUIElementPerformAction(one.element, "AXPress" as CFString) == .success
    return true
  }
  if !done { fail("nothing to press is called \(label)") }
case "wait":
  if !until(Double(words[3]) ?? 0, { all(process()).contains { one in one.names.contains { $0.contains(words[2]) } } }) { fail("not there: \(words[2])") }
case "panel":
  if !until(Double(words[2]) ?? 0, { all(process()).contains(where: isPanel) }) { fail("no dialog") }
case "key":
  var flags = CGEventFlags()
  if words.contains("cmd") { flags.insert(.maskCommand) }
  if words.contains("shift") { flags.insert(.maskShift) }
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
default: fail("unknown: \(command)")
}
