// What a person sees and what it costs, for any app: records the screen, does something with the keyboard, and says when
// the picture came. The app takes no part in it, so every app is measured the same way.
//   watch '<JSON>'    one line of JSON on stdout
// {"name", "seconds", "programs": [parts of paths], "pictures": <folder>, "before": [steps], "do": [steps],
//  "expect": [texts that have to stand there at the end], "crop": [x, y, width, height] of the window, "width": points,
//  "dot": whether every picture is to be recorded, "look": the part of the window that is compared, else the conversation, "after": [steps], not timed}
// A step: {"key": "cmd+3"} | {"type": "words"} | {"wait": ms} | {"scroll": points, "for": seconds} | {"launch": <app>}
//   | {"keys": "words", "every": ms}, whose letters are timed one by one.
//   | {"until": <picture>, "look": [part of the screen], "most": ms}: waits until the text of that part stands on the screen
//   | {"key": "cmd+3", "unless": <picture>, "look": [part of the screen], "every": ms}: again and again until it stands there
// These pictures are what "keep": <file> wrote at the end of an earlier task. Both only after a "launch", when the whole
// screen is recorded; "look" is then a part of the screen too.
// Times count from the first of "do", by the moment a frame was on the display.
//   watch screen      the largest size up to 1920 points that the display offers
//   watch rule <file> which pictures of a kept scrolling count as a movement of the page, for check.mjs
import AppKit
import CoreMedia
import ScreenCaptureKit
import Vision

struct Failure: Error { let why: String }
var base = mach_timebase_info_data_t()
mach_timebase_info(&base)
func ms(_ from: UInt64, _ to: UInt64) -> Double { (Double(to) - Double(from)) * Double(base.numer) / Double(base.denom) / 1e6 }
func round1(_ value: Double) -> Double { (value * 10).rounded() / 10 }

if CommandLine.arguments.count == 2, CommandLine.arguments[1] == "screen" {
  let modes = (CGDisplayCopyAllDisplayModes(CGMainDisplayID(), nil) as? [CGDisplayMode] ?? []).filter { $0.isUsableForDesktopGUI() && $0.width <= 1920 }
  if let best = modes.max(by: { ($0.width * $0.height, $0.pixelWidth) < ($1.width * $1.height, $1.pixelWidth) }) {
    var change: CGDisplayConfigRef?
    CGBeginDisplayConfiguration(&change)
    CGConfigureDisplayWithDisplayMode(change, CGMainDisplayID(), best, nil)
    CGCompleteDisplayConfiguration(change, .forSession)
  }
  print("\(CGDisplayPixelsWide(CGMainDisplayID()))x\(CGDisplayPixelsHigh(CGMainDisplayID()))")
  exit(0)
}
/// Whether the page has moved from one picture to another, each given as its lines: the greys of a line together. It has when
/// half of the written lines or more are others. A picture can differ in something else only: a mark that blinks, a line that
/// fades. Most lines are empty, so what most have is an empty one.
func pageMoved(_ was: [Int], _ now: [Int]) -> Bool {
  guard let empty = Dictionary(grouping: was, by: { $0 }).max(by: { ($0.value.count, $0.key) < ($1.value.count, $1.key) })?.key else { return false }
  let written = zip(was, now).filter { abs($0 - empty) > 200 || abs($1 - empty) > 200 }
  return !written.isEmpty && written.filter { abs($0 - $1) > 100 }.count * 2 >= written.count
}
if CommandLine.arguments.count == 3, CommandLine.arguments[1] == "rule" {
  guard let tapes = try JSONSerialization.jsonObject(with: Data(contentsOf: URL(fileURLWithPath: CommandLine.arguments[2]))) as? [[String: Any]] else { throw Failure(why: "no tapes") }
  let found = try tapes.map { tape in
    guard let pictures = tape["pictures"] as? [[Int]] else { throw Failure(why: "no pictures") }
    var was = pictures[0], moves: [Int] = []
    for (i, now) in pictures.enumerated().dropFirst() where pageMoved(was, now) { moves.append(i); was = now }
    return moves
  }
  print(String(data: try JSONSerialization.data(withJSONObject: found), encoding: .utf8)!)
  exit(0)
}
guard CommandLine.arguments.count == 2, let given = try JSONSerialization.jsonObject(with: Data(CommandLine.arguments[1].utf8)) as? [String: Any],
  let name = given["name"] as? String, let seconds = given["seconds"] as? Double, let programs = given["programs"] as? [String]
else { throw Failure(why: "watch '<JSON>'") }
let steps = given["do"] as? [[String: Any]] ?? []
let launches = steps.contains { $0["launch"] != nil }

// Whom macOS holds responsible for a process: WebKit's own are started by the system for an app.
typealias Responsible = @convention(c) (pid_t) -> pid_t
let responsible = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "responsibility_get_pid_responsible_for_pid").map { unsafeBitCast($0, to: Responsible.self) }
func program(_ pid: pid_t) -> String {
  var path = [CChar](repeating: 0, count: 4096)
  proc_pidpath(pid, &path, 4096)
  return String(cString: path)
}
// The app's processes: its own programs, what they started, and WebKit's for it. The stand-in for an agent is the same
// for both apps and not the app's: `node` and what it started are left out.
func processes() -> [pid_t] {
  var all = [pid_t](repeating: 0, count: 8192)
  let n = Int(proc_listallpids(&all, Int32(all.count * MemoryLayout<pid_t>.size)))
  var parent: [pid_t: pid_t] = [:], mine = Set<pid_t>(), web: [pid_t] = [], agents = Set<pid_t>()
  for pid in all.prefix(n) where pid > 0 {
    var info = proc_bsdinfo()
    proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, Int32(MemoryLayout<proc_bsdinfo>.size))
    parent[pid] = pid_t(info.pbi_ppid)
    let path = program(pid)
    if programs.contains(where: { path.contains($0) }) { mine.insert(pid) }
    if path.contains("com.apple.WebKit") { web.append(pid) }
    if (path as NSString).lastPathComponent == "node" { agents.insert(pid) }
  }
  for pid in web { if let of = responsible?(pid), mine.contains(of) { mine.insert(pid) } }
  func spread(_ set: inout Set<pid_t>, not: Set<pid_t>) {
    var more = true
    while more { more = false; for (pid, up) in parent where set.contains(up) && !set.contains(pid) && !not.contains(pid) { set.insert(pid); more = true } }
  }
  spread(&agents, not: mine)
  spread(&mine, not: agents)
  return mine.sorted()
}
/// What one process has used since it began.
struct Spent { var cpu = 0.0, memory = 0.0, read = 0.0, wakes = 0.0 }
func spent(_ pid: pid_t) -> Spent? {
  var info = rusage_info_v4()
  let ok = withUnsafeMutablePointer(to: &info) { $0.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) { proc_pid_rusage(pid, RUSAGE_INFO_V4, $0) } }
  guard ok == 0 else { return nil }
  return Spent(cpu: ms(0, info.ri_user_time + info.ri_system_time), memory: Double(info.ri_phys_footprint) / 1e6, read: Double(info.ri_diskio_bytesread) / 1e6, wakes: Double(info.ri_pkg_idle_wkups + info.ri_interrupt_wkups))
}
/// Memory now, and the rest since the first look. A process that came later counts from its beginning.
struct Use { var cpu = 0.0, memory = 0.0, read = 0.0, wakes = 0.0, one: [String: Double] = [:] }
var atStart: [pid_t: Spent] = [:], latest: [pid_t: Spent] = [:], measuring = false
func use() -> Use {
  var sum = Use()
  for pid in processes() {
    guard let one = spent(pid) else { continue }
    sum.memory += one.memory
    sum.one["\((program(pid) as NSString).lastPathComponent) \(pid)"] = one.memory.rounded()
    if atStart[pid] == nil { atStart[pid] = measuring ? Spent() : one }
    latest[pid] = one
  }
  // One that has ended keeps what it had used when it was last looked at.
  for (pid, now) in latest {
    let was = atStart[pid] ?? Spent()
    sum.cpu += now.cpu - was.cpu
    sum.read += now.read - was.read
    sum.wakes += now.wakes - was.wakes
  }
  return sum
}
let W = given["width"] as? Int ?? 640
final class Tape: NSObject, SCStreamOutput, SCStreamDelegate {
  var frames: [(at: UInt64, grey: [UInt8])] = []
  var H = 0
  let lock = NSLock()
  func stream(_ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer, of type: SCStreamOutputType) {
    guard let info = (CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false) as? [[SCStreamFrameInfo: Any]])?.first,
      let status = info[.status] as? Int, SCFrameStatus(rawValue: status) == .complete, let at = info[.displayTime] as? UInt64, let image = sample.imageBuffer
    else { return }
    CVPixelBufferLockBaseAddress(image, .readOnly)
    defer { CVPixelBufferUnlockBaseAddress(image, .readOnly) }
    let w = CVPixelBufferGetWidth(image), h = CVPixelBufferGetHeight(image), row = CVPixelBufferGetBytesPerRow(image)
    let from = CVPixelBufferGetBaseAddress(image)!.assumingMemoryBound(to: UInt8.self)
    var grey = [UInt8](repeating: 0, count: w * h)
    grey.withUnsafeMutableBufferPointer { to in
      for y in 0..<h { let line = from + y * row; for x in 0..<w { let p = line + x * 4; to[y * w + x] = UInt8((Int(p[0]) + 2 * Int(p[1]) + Int(p[2])) >> 2) } }
    }
    lock.lock()
    H = h
    frames.append((at, grey))
    lock.unlock()
  }
  func stream(_ stream: SCStream, didStopWithError error: Error) { FileHandle.standardError.write(Data("the recording stopped: \(error)\n".utf8)) }
}
let tape = Tape()
/// Text and signs: what differs from most of its own line, so that a marked row or another shade of the page is the same.
func ink(_ grey: [UInt8], _ look: [Double]) -> Set<Int> {
  let h = grey.count / W
  let x0 = Int(Double(W) * look[0]), x1 = Int(Double(W) * (look[0] + look[2]))
  let y0 = Int(Double(h) * look[1]), y1 = Int(Double(h) * (look[1] + look[3]))
  var found = Set<Int>()
  for y in y0..<y1 {
    let line = Array(grey[(y * W + x0)..<(y * W + x1)])
    let usual = Int(line.sorted()[line.count / 2])
    for (i, value) in line.enumerated() where abs(Int(value) - usual) > 25 { found.insert(y * W + x0 + i) }
  }
  return found
}
/// Whether the text of a kept picture stands on the screen now, and since which moment it was seen: at least four fifths of it,
/// because the times in the list go on.
func stands(_ file: String, _ look: [Double]) throws -> () -> UInt64? {
  let kept = [UInt8](try Data(contentsOf: URL(fileURLWithPath: file)))
  let wanted = ink(kept, look)
  guard wanted.count > 200 else { throw Failure(why: "no text in \(file)") }
  return {
    guard let now = tape.lock.withLock({ tape.frames.last }), now.grey.count == kept.count else { return nil }
    return ink(now.grey, look).intersection(wanted).count * 5 >= wanted.count * 4 ? now.at : nil
  }
}
func picture(_ grey: [UInt8], _ h: Int, _ file: String) {
  let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: W, pixelsHigh: h, bitsPerSample: 8, samplesPerPixel: 1, hasAlpha: false, isPlanar: false, colorSpaceName: .deviceWhite, bytesPerRow: W, bitsPerPixel: 8)!
  grey.withUnsafeBufferPointer { rep.bitmapData!.update(from: $0.baseAddress!, count: W * h) }
  try? rep.representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath: file))
}

let CODES: [String: Int] = ["1": 18, "2": 19, "3": 20, "4": 21, "5": 23, "6": 22, "7": 26, "8": 28, "a": 0, "c": 8, "d": 2, "f": 3, "j": 38, "k": 40, "n": 45, "p": 35, "return": 36, "escape": 53, "delete": 51, "end": 119, ",": 43]
func key(_ combination: String) throws {
  let parts = combination.split(separator: "+").map(String.init)
  guard let code = CODES[parts.last ?? ""] else { throw Failure(why: "no such key: \(combination)") }
  var flags = CGEventFlags()
  if parts.contains("cmd") { flags.insert(.maskCommand) }
  if parts.contains("shift") { flags.insert(.maskShift) }
  if parts.contains("ctrl") { flags.insert(.maskControl) }
  // The command key goes down and up by itself too: else an app believes that it is still held.
  func command(_ down: Bool) {
    guard flags.contains(.maskCommand) else { return }
    let event = CGEvent(keyboardEventSource: nil, virtualKey: 55, keyDown: down)
    event?.type = .flagsChanged
    event?.flags = down ? .maskCommand : []
    event?.post(tap: .cghidEventTap)
    usleep(8_000)
  }
  command(true)
  for down in [true, false] {
    let event = CGEvent(keyboardEventSource: nil, virtualKey: CGKeyCode(code), keyDown: down)
    event?.flags = flags
    event?.post(tap: .cghidEventTap)
    usleep(8_000)
  }
  command(false)
}
func letter(_ unit: UInt16) {
  var one = unit
  for down in [true, false] {
    let event = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: down)
    event?.flags = []
    event?.keyboardSetUnicodeString(stringLength: 1, unicodeString: &one)
    event?.post(tap: .cghidEventTap)
    usleep(4_000)
  }
}
var pressed: [UInt64] = []
/// How long from one turn of the wheel to the next, how late each came, and when the last scrolling began.
let TURN = 1000.0 / 60
var late: [Double] = [], wheeled: UInt64 = 0
/// The wheel turns 60 times a second by a clock of its own, on a thread that the system wakes in time. `usleep` here took
/// 60 ms and more for 16 on a virtual Mac.
func wheel(_ points: Int32, _ time: Double) {
  let ticks = { (ms: Double) in UInt64(ms * 1e6 * Double(base.denom) / Double(base.numer)) }
  let over = DispatchSemaphore(value: 0)
  late = []
  let thread = Thread {
    var policy = thread_time_constraint_policy_data_t(period: UInt32(ticks(TURN)), computation: UInt32(ticks(1)), constraint: UInt32(ticks(3)), preemptible: 1)
    let size = MemoryLayout<thread_time_constraint_policy_data_t>.size / MemoryLayout<integer_t>.size
    _ = withUnsafeMutablePointer(to: &policy) { $0.withMemoryRebound(to: integer_t.self, capacity: size) { thread_policy_set(pthread_mach_thread_np(pthread_self()), thread_policy_flavor_t(THREAD_TIME_CONSTRAINT_POLICY), $0, mach_msg_type_number_t(size)) } }
    wheeled = mach_absolute_time()
    for i in 0..<Int((time * 60).rounded()) {
      let due = wheeled + ticks(Double(i) * TURN)
      mach_wait_until(due)
      late.append(ms(due, mach_absolute_time()))
      CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1, wheel1: points, wheel2: 0, wheel3: 0)?.post(tap: .cghidEventTap)
    }
    mach_wait_until(wheeled + ticks(time * 1000))
    over.signal()
  }
  thread.qualityOfService = .userInteractive
  thread.start()
  over.wait()
}
/// When the task began, when what it waited for was there, and how often the key was pressed until it did something.
var start: UInt64 = 0, came: Double?, presses = 0
func perform(_ step: [String: Any]) throws {
  let look = step["look"] as? [Double] ?? [0, 0, 1, 1]
  if let file = step["until"] as? String, let most = step["most"] as? Double {
    let there = try stands(file, look), from = mach_absolute_time()
    while came == nil, ms(from, mach_absolute_time()) < most { if let at = there() { came = ms(start, at) } else { usleep(8_000) } }
  }
  if let combination = step["key"] as? String, let file = step["unless"] as? String, let every = step["every"] as? Double {
    let there = try stands(file, look)
    while there() == nil, ms(start, mach_absolute_time()) < seconds * 1000 - 2000 {
      try key(combination)
      presses += 1
      let from = mach_absolute_time()
      while ms(from, mach_absolute_time()) < every, there() == nil { usleep(8_000) }
    }
  } else if let combination = step["key"] as? String { try key(combination) }
  if let words = step["type"] as? String { for unit in words.utf16 { letter(unit) } }
  if let words = step["keys"] as? String { for unit in words.utf16 { pressed.append(mach_absolute_time()); letter(unit); usleep(UInt32((step["every"] as? Int ?? 150) * 1000 - 8_000)) } }
  if let pause = step["wait"] as? Int { usleep(UInt32(pause * 1000)) }
  if let points = step["scroll"] as? Int, let time = step["for"] as? Double { wheel(Int32(points), time) }
  if let app = step["launch"] as? String {
    let options = NSWorkspace.OpenConfiguration()
    options.createsNewApplicationInstance = true
    options.environment = step["environment"] as? [String: String] ?? [:]
    NSWorkspace.shared.openApplication(at: URL(fileURLWithPath: app), configuration: options) { _, error in
      if let error { FileHandle.standardError.write(Data("\(name): \(error)\n".utf8)) }
    }
  }
}

func ownWindow() async throws -> SCWindow? {
  let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
  let mine = Set(processes())
  return content.windows.filter { mine.contains($0.owningApplication?.processID ?? -1) && $0.windowLayer == 0 && $0.frame.width > 300 }
    .max { $0.frame.width * $0.frame.height < $1.frame.width * $1.frame.height }
}
let display = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true).displays[0]
var area = display.frame
if !launches {
  guard let window = try await ownWindow() else { print("{\"name\":\"\(name)\",\"error\":\"no window\"}"); exit(1) }
  area = window.frame
  // The mouse rests over the conversation, where the wheel turns.
  CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: CGPoint(x: area.minX + area.width * 0.55, y: area.minY + area.height * 0.45), mouseButton: .left)?.post(tap: .cghidEventTap)
}
let whole = area
if let crop = given["crop"] as? [Double] { area = CGRect(x: area.minX + area.width * crop[0], y: area.minY + area.height * crop[1], width: area.width * crop[2], height: area.height * crop[3]) }
for step in given["before"] as? [[String: Any]] ?? [] { try perform(step) }

let set = SCStreamConfiguration()
set.sourceRect = area
set.width = W
set.height = Int(Double(W) * area.height / area.width)
set.minimumFrameInterval = CMTime(value: 1, timescale: 120)
set.queueDepth = 8
set.pixelFormat = kCVPixelFormatType_32BGRA
set.showsCursor = false
let filter = SCContentFilter(display: display, excludingWindows: [])
let stream = SCStream(filter: filter, configuration: set, delegate: tape)
try stream.addStreamOutput(tape, type: .screen, sampleHandlerQueue: DispatchQueue(label: "tape", qos: .userInteractive))
// macOS leaves a small change out of the recording now and then, a single letter, until something else changes. So a dot in
// the corner changes with every picture of the display, and each comes whole. Not where the pauses between them count.
var dot: NSWindow?
if given["dot"] as? Bool == true {
  NSApplication.shared.setActivationPolicy(.accessory)
  let up = display.frame.height - area.maxY
  let window = NSWindow(contentRect: NSRect(x: area.maxX - 8, y: up + 2, width: 4, height: 4), styleMask: .borderless, backing: .buffered, defer: false)
  window.level = .statusBar
  window.ignoresMouseEvents = true
  window.contentView?.wantsLayer = true
  let turn = CABasicAnimation(keyPath: "backgroundColor")
  turn.fromValue = NSColor.black.cgColor
  turn.toValue = NSColor.white.cgColor
  turn.duration = 0.1
  turn.autoreverses = true
  turn.repeatCount = .infinity
  window.contentView?.layer?.add(turn, forKey: "turn")
  window.orderFrontRegardless()
  CATransaction.flush()
  RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.3))
  dot = window
}
try await stream.startCapture()
try await Task.sleep(nanoseconds: 800_000_000)

let before = use()
measuring = true
start = mach_absolute_time()
let peak = UnsafeMutablePointer<Double>.allocate(capacity: 1)
peak.pointee = before.memory
let looks = DispatchQueue(label: "use", qos: .utility)
let looking = DispatchSource.makeTimerSource(queue: looks)
looking.schedule(deadline: .now() + 0.4, repeating: 0.5)
looking.setEventHandler { peak.pointee = max(peak.pointee, use().memory) }
looking.resume()
for step in steps { try perform(step) }
let done = mach_absolute_time()
let left = seconds * 1000 - ms(start, mach_absolute_time())
if left > 0 { try await Task.sleep(nanoseconds: UInt64(left * 1e6)) }
looking.cancel()
let after = looks.sync { use() }, took = ms(start, mach_absolute_time())
try? await stream.stopCapture()
let (frames, H) = tape.lock.withLock { (tape.frames, tape.H) }

var out: [String: Any] = [
  "name": name, "window": "\(Int(whole.width))x\(Int(whole.height))", "seconds": round1(took / 1000), "cpu_ms": after.cpu.rounded(), "mb_before": before.memory.rounded(),
  "mb_after": after.memory.rounded(), "mb_peak": max(peak.pointee, after.memory).rounded(), "read_mb": round1(after.read), "wakes": after.wakes.rounded(), "processes": after.one,
]
let later = frames.filter { $0.at >= start }
out["frames"] = later.count
if let came { out["came_ms"] = round1(came) }
if presses > 0 { out["presses"] = presses }
if let last = frames.last, let file = given["keep"] as? String { try Data(last.grey).write(to: URL(fileURLWithPath: file)) }
// Where the window stands, in parts of the screen.
if launches, let place = try await ownWindow()?.frame {
  let parts: [CGFloat] = [(place.minX - area.minX) / area.width, (place.minY - area.minY) / area.height, place.width / area.width, place.height / area.height]
  out["place"] = parts.map { Double($0) }
}
if let last = frames.last, let first = frames.last(where: { $0.at < start }) ?? frames.first {
  let all = 0..<W, full = 0..<H
  // Where the conversation stands: right of the list, under the bar at the top, above the message field.
  let look: [Double] = given["look"] as? [Double] ?? (launches || given["crop"] != nil ? [0, 0, 1, 1] : [0.30, 0.10, 0.66, 0.68])
  let xs = Int(Double(W) * look[0])..<Int(Double(W) * (look[0] + look[2])), ys = Int(Double(H) * look[1])..<Int(Double(H) * (look[1] + look[3]))
  func apart(_ a: [UInt8], _ b: [UInt8], _ xs: Range<Int>, _ ys: Range<Int>) -> Double {
    var n = 0
    a.withUnsafeBufferPointer { a in b.withUnsafeBufferPointer { b in for y in ys { for x in xs where abs(Int(a[y * W + x]) - Int(b[y * W + x])) > 14 { n += 1 } } } }
    return Double(n) / Double(xs.count * ys.count)
  }
  if pressed.isEmpty {
    let some = later.count > 2400 ? later.enumerated().filter { $0.offset % 2 == 0 }.map { $0.element } : later
    let left = some.map { apart($0.grey, last.grey, xs, ys) }, moved = some.map { apart($0.grey, first.grey, all, full) }
    let total = apart(first.grey, last.grey, xs, ys)
    func at(_ i: Int?) -> Any { i.map { round1(ms(start, some[$0].at)) } ?? NSNull() }
    let begun = moved.firstIndex { $0 > 0.0005 }
    func stays(_ below: Double) -> Int? {
      guard let i = left.lastIndex(where: { $0 >= below }) else { return begun }
      return i + 1 < left.count ? i + 1 : nil
    }
    // A fifth of the change may still be missing; for a small change, a short message, no more than half of it.
    // A start changes the whole screen, most of it by the empty window: there only a hundredth of the screen.
    let nearly = launches ? 0.01 : min(max(0.01, total * 0.2), total * 0.5)
    out["changed"] = (total * 1000).rounded() / 1000
    out["first_ms"] = at(begun)
    out["shown_ms"] = at(stays(nearly))
    out["still_ms"] = at(stays(0.004))
    // The last small thing too, such as a number that comes later.
    out["whole_ms"] = at(stays(0.001))
    // Smaller still, such as a word of four letters: only a text cursor that blinks is less.
    let fine = stays(0.0005)
    out["fine_ms"] = at(fine)
    // It was still changing when the recording ended: the time is not that of the end.
    if given["dot"] as? Bool == true, stays(nearly).map({ ms(start, some[$0].at) > seconds * 1000 - 500 }) ?? true { out["error"] = "not finished in \(seconds) s" }
    // What it waited for never came, or was there without a press: the time is not that of a person who presses.
    if steps.contains(where: { $0["until"] != nil }), came == nil || presses == 0 { out["error"] = came == nil ? "the list did not come" : "nothing had to be pressed" }
    if steps.contains(where: { $0["scroll"] != nil }) {
      // The recording can bring the same picture twice.
      var drawn: [(at: UInt64, grey: [UInt8])] = []
      for frame in later where (drawn.last?.grey ?? first.grey) != frame.grey { drawn.append(frame) }
      // Between the list and what stands at the right.
      let page = [0.30, 0.10, 0.40, 0.60], top = Int(Double(H) * page[1]), bottom = Int(Double(H) * (page[1] + page[3]))
      let turning = drawn.filter { $0.at >= wheeled && $0.at < done }
      func lines(_ grey: [UInt8]) -> [Int] { (top..<bottom).map { y in (Int(Double(W) * page[0])..<Int(Double(W) * (page[0] + page[2]))).reduce(0) { $0 + Int(grey[y * W + $1]) } } }
      var was = lines((frames.last { $0.at < wheeled } ?? first).grey), moves: [UInt64] = []
      // Against the page as it was when it moved last, so that a slow movement counts too.
      for frame in turning {
        let now = lines(frame.grey)
        if pageMoved(was, now) { moves.append(frame.at); was = now }
      }
      // Only while the wheel turns, from its first to its last moment: a page that stands still is one long pause.
      let edges = [wheeled] + moves + [done]
      let gaps = zip(edges.dropFirst(), edges).map { ms($1, $0) }, stood = gaps.filter { $0 > 50 }
      out["page_first_ms"] = moves.first.map { round1(ms(wheeled, $0)) } ?? NSNull()
      out["page_moves"] = moves.count
      out["page_gap_ms"] = (gaps.max() ?? 0).rounded()
      out["page_stops"] = stood.count
      out["page_stood_ms"] = stood.reduce(0, +).rounded()
      out["wheel_ms"] = ms(wheeled, done).rounded()
      out["turns"] = late.count
      out["turn_late_ms"] = round1(late.max() ?? 0)
      out["pictures_differ"] = turning.count
      // A pause of the wheel is none of the app: with a turn that came when the next was due, the round says nothing.
      if let most = late.max(), most > TURN { out["error"] = "the wheel did not keep time: a turn came \(Int(most.rounded())) ms late" }
      // How long half of the page or more had nothing on it: text that had not come yet.
      var bare = 0.0
      for (i, frame) in turning.enumerated() {
        let written = Set(ink(frame.grey, page).map { $0 / W })
        var empty = 0, most = 0
        for y in top..<bottom { empty = written.contains(y) ? 0 : empty + 1; most = max(most, empty) }
        if most * 2 >= bottom - top { bare += ms(frame.at, i + 1 < turning.count ? turning[i + 1].at : done) }
      }
      out["bare_ms"] = bare.rounded()
    }
    out["curve"] = zip(some, left).map { [ms(start, $0.at).rounded(), ($1 * 1000).rounded() / 1000] }.enumerated().filter { $0.offset < 40 || $0.offset % 8 == 0 }.map { $0.element }
    if let folder = given["pictures"] as? String {
      try? FileManager.default.createDirectory(atPath: folder, withIntermediateDirectories: true)
      if let i = stays(nearly) { picture(some[i].grey, H, "\(folder)/\(name)-shown.png"); if i > 0 { picture(some[i - 1].grey, H, "\(folder)/\(name)-before.png") } }
      if given["fine"] as? Bool == true, let i = fine { picture(some[i].grey, H, "\(folder)/\(name)-fine.png"); if i > 0 { picture(some[i - 1].grey, H, "\(folder)/\(name)-fine-before.png") } }
      picture(last.grey, H, "\(folder)/\(name)-end.png")
    }
  } else {
    // Each letter: the first frame after it that differs from the one that stood there when it was pressed. One that is
    // not there when the next is pressed counts with all the time that it had.
    var late: [Double] = [], missed = 0
    /// Wider than the text cursor, which blinks between two letters: a space moves it, and that is wide enough.
    func written(_ a: [UInt8], _ b: [UInt8]) -> Bool {
      var from = W, to = -1
      for y in 0..<(H - 12) { for x in 0..<W where abs(Int(a[y * W + x]) - Int(b[y * W + x])) > 14 { from = min(from, x); to = max(to, x) } }  // above the dot
      return to - from >= 3
    }
    for (i, at) in pressed.enumerated() {
      guard let was = frames.last(where: { $0.at < at }) else { continue }
      let until = i + 1 < pressed.count ? pressed[i + 1] : done
      if let seen = frames.first(where: { $0.at >= at && $0.at < until && written(was.grey, $0.grey) }) { late.append(round1(ms(at, seen.at))) } else { missed += 1; late.append(round1(ms(at, until))) }
    }
    out["letters_ms"] = late
    out["letters_missed"] = missed
    if let folder = given["pictures"] as? String { try? FileManager.default.createDirectory(atPath: folder, withIntermediateDirectories: true); picture(last.grey, H, "\(folder)/\(name)-end.png") }
  }
}
// The words that have to be there: without them the time is that of something else, an error or an empty page.
let expect = given["expect"] as? [String] ?? []
if !expect.isEmpty {
  let plain = { (text: String) in text.lowercased().filter { $0.isLetter || $0.isNumber } }
  let window = try await ownWindow()?.frame ?? CGRect(x: 0, y: 0, width: display.width, height: display.height)
  var seen = "", missing = expect
  // Small letters on a screen without Retina are misread now and then: other sizes, before it counts as not there.
  for size in [2.0, 3.0, 1.0] where !missing.isEmpty {
    let shot = SCStreamConfiguration()
    shot.sourceRect = window
    shot.width = Int(window.width * size)
    shot.height = Int(window.height * size)
    let image: CGImage = try await withCheckedThrowingContinuation { done in
      SCScreenshotManager.captureImage(contentFilter: filter, configuration: shot) { image, error in
        if let image { done.resume(returning: image) } else { done.resume(throwing: error ?? Failure(why: "no picture")) }
      }
    }
    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .accurate
    request.usesLanguageCorrection = false
    try VNImageRequestHandler(cgImage: image).perform([request])
    seen += plain((request.results ?? []).flatMap { $0.topCandidates(3).map(\.string) }.joined(separator: " ")) + "\n"
    missing = missing.filter { !seen.contains(plain($0)) }
  }
  out["ok"] = missing.isEmpty
  if !missing.isEmpty { out["missing"] = missing; out["seen"] = seen }
}
for step in given["after"] as? [[String: Any]] ?? [] { try perform(step) }
print(String(data: try JSONSerialization.data(withJSONObject: out, options: [.sortedKeys]), encoding: .utf8)!)
exit(0)
