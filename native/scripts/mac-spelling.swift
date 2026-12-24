// The message field of the app, for native/scripts/mac-spelling.
import AppKit
import ApplicationServices

let words = Array(CommandLine.arguments.dropFirst())
let app = AXUIElementCreateApplication(pid_t(words[0]) ?? 0)
func read(_ element: AXUIElement, _ name: String) -> CFTypeRef? {
  var value: CFTypeRef?
  return AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success ? value : nil
}
func find(_ element: AXUIElement, _ depth: Int) -> AXUIElement? {
  let role = read(element, "AXRole") as? String ?? ""
  let names = ["AXDescription", "AXTitle"].compactMap { read(element, $0) as? String }
  if role == "AXTextArea" && names.contains("Message") { return element }
  guard depth < 60 else { return nil }
  for child in read(element, "AXChildren") as? [AXUIElement] ?? [] {
    if let found = find(child, depth + 1) { return found }
  }
  return nil
}
func post(_ event: CGEvent?) { event?.post(tap: .cghidEventTap); usleep(30_000) }
if words[1] == "keys" {
  // Letters and spaces, ten in a second.
  for i in 0..<(Int(words[2]) ?? 0) {
    var one = Array(" word".utf16)[i % 5]
    for down in [true, false] {
      let event = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: down)
      event?.flags = []
      event?.keyboardSetUnicodeString(stringLength: 1, unicodeString: &one)
      event?.post(tap: .cghidEventTap)
    }
    usleep(100_000)
  }
  exit(0)
}
guard let field = find(app, 0), let place = read(field, "AXPosition"), let extent = read(field, "AXSize") else {
  FileHandle.standardError.write(Data("no message field\n".utf8)); exit(1)
}
var at = CGPoint(), size = CGSize()
AXValueGetValue(place as! AXValue, .cgPoint, &at)
AXValueGetValue(extent as! AXValue, .cgSize, &size)
let point = CGPoint(x: at.x + (Double(words[2]) ?? 0), y: at.y + min(10, size.height / 2))
let right = words[1] == "right"
let kinds: [CGEventType] = right ? [.mouseMoved, .rightMouseDown, .rightMouseUp] : [.mouseMoved, .leftMouseDown, .leftMouseUp]
for kind in kinds {
  post(CGEvent(mouseEventSource: nil, mouseType: kind, mouseCursorPosition: point, mouseButton: right ? .right : .left))
}
