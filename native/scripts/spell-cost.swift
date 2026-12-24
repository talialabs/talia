// What one check of a whole text costs: until the answer, on the asking thread, and in the system's own process.
import AppKit
func cpuOfService() -> Double {
  let p = Process(); p.launchPath = "/bin/sh"; let out = Pipe(); p.standardOutput = out
  p.arguments = ["-c", "ps -axo time,comm | grep -i applespell | grep -v grep | awk '{split($1,a,\":\"); s+=a[1]*60+a[2]} END{print s+0}'"]
  p.launch(); p.waitUntilExit()
  return Double(String(data: out.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8)!.trimmingCharacters(in: .whitespacesAndNewlines)) ?? 0
}
let checker = NSSpellChecker.shared
let para = "This is a paragrph of ordinary prose with some words in it, about forty words long so that it looks like what one writes to an agent in the message field, with a name like fooBar and one sentence more.\n\n"
for kb in [1, 5, 10, 20, 50, 100, 300] {
  var text = ""; while text.utf8.count < kb * 1024 { text += para }
  let rounds = 20; var waited = 0.0, asked = 0.0, longest = 0.0; let before = cpuOfService(); var found = 0
  for i in 0..<rounds {
    let one = text + "x\(i)"; var done = false; let start = CFAbsoluteTimeGetCurrent()
    checker.requestChecking(of: one, range: NSRange(location: 0, length: (one as NSString).length), types: NSTextCheckingResult.CheckingType.spelling.rawValue, options: nil, inSpellDocumentWithTag: 0) { _, r, _, _ in DispatchQueue.main.async { found = r.count; done = true } }
    asked += CFAbsoluteTimeGetCurrent() - start
    while !done { RunLoop.main.run(mode: .default, before: Date(timeIntervalSinceNow: 0.001)) }
    let took = CFAbsoluteTimeGetCurrent() - start; waited += took; longest = max(longest, took)
  }
  print(String(format: "%4d kB: answer %.1f ms (longest %.1f), asking thread %.2f ms, the system's process %.1f ms, %d marks", kb, waited / Double(rounds) * 1000, longest * 1000, asked / Double(rounds) * 1000, (cpuOfService() - before) / Double(rounds) * 1000, found))
}
for word in ["wrnog", "recieve", "teh"] { print(word, checker.guesses(forWordRange: NSRange(location: 0, length: (word as NSString).length), in: word, language: nil, inSpellDocumentWithTag: 0) ?? []) }
print("language:", checker.language(), "automatic:", checker.automaticallyIdentifiesLanguages)
func marks(_ s: String) -> [String] { var a = 0; var r = [String](); let n = s as NSString; while a < n.length { let x = checker.checkSpelling(of: s, startingAt: a); if x.length == 0 || x.location < a { break }; r.append(n.substring(with: x)); a = x.location + x.length }; return r }
for s in ["Das ist ein ganz normaler Satz auf Deutsch mit einem Feler darin.", "日本語のテキスト teh", "src/main.rs fooBar snake_case std::fmt --verbose https://example.com/abc utf8 .env"] { print(s, "->", marks(s)) }
