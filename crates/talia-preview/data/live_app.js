// Runs before the scripts of an MCP app that somebody looks at as it runs, in the app's own world.
// The app has no frame around it here, so this stands where the web app's host stands: what the app
// posts to its parent goes to the viewer, who decides what it may ask for. What the viewer says
// comes back as a message from that parent.
(() => {
  if (window !== window.top) return;
  const secret = "__SECRET__";
  const host = Object.freeze({
    postMessage(data) {
      try {
        window.taliaApp(secret + JSON.stringify(data));
      } catch {}
    },
  });
  Object.defineProperty(window, "parent", { value: host, configurable: false });
  // The web app lets an app write the clipboard if the server of its tool declared that, and lets
  // any app copy with `execCommand` after a press. Here the clipboard is the viewer's, so what is
  // written goes to them and they say whether they took it; the browser's own is nobody's.
  const copies = "__COPIES__" === "1";
  // The viewer's limit too, in bytes of UTF-8.
  const most = 200000;
  const encoder = new TextEncoder();
  const fits = (text) => encoder.encode(text).length <= most;
  const active = () => navigator.userActivation?.isActive === true;
  const denied = () => new DOMException("Write permission denied.", "NotAllowedError");
  const waiting = new Map();
  let asked = 0;
  window.addEventListener(
    "message",
    (event) => {
      const id = event.data?.["talia/copied"];
      if (event.source !== host || id === undefined) return;
      event.stopImmediatePropagation();
      const answer = waiting.get(id);
      waiting.delete(id);
      answer?.(event.data.ok === true);
    },
    true,
  );
  const copy = (text) =>
    new Promise((resolve, reject) => {
      if (!copies || !active() || !fits(text)) return reject(denied());
      asked += 1;
      waiting.set(asked, (ok) => (ok ? resolve() : reject(denied())));
      // Half a character would be refused on the way, and nobody would answer.
      host.postMessage({ "talia/clipboard": text.toWellFormed(), "talia/id": asked });
    });
  const fixed = (value) => ({ value, writable: false, configurable: false });
  if (window.Clipboard) {
    Object.defineProperties(window.Clipboard.prototype, {
      writeText: fixed((text) => copy(String(text))),
      // Only words reach the viewer.
      write: fixed(async (items) => {
        for (const item of items) {
          if (item.types.includes("text/plain")) {
            return copy(await (await item.getType("text/plain")).text());
          }
        }
        throw denied();
      }),
    });
  }
  const run = Document.prototype.execCommand;
  const selected = () => {
    const at = document.activeElement;
    if (typeof at?.selectionStart === "number" && at.selectionStart !== at.selectionEnd) {
      return at.value.slice(at.selectionStart, at.selectionEnd);
    }
    return String(window.getSelection() ?? "");
  };
  Object.defineProperty(Document.prototype, "execCommand", {
    configurable: false,
    writable: false,
    value: function (command, ...rest) {
      const name = String(command).toLowerCase();
      if (name !== "copy" && name !== "cut") return run.call(this, command, ...rest);
      if (!active()) return false;
      // Read before it runs: a cut takes the words away.
      const before = selected();
      // A cut that could not be taken must not take them.
      if (name === "cut" && !fits(before)) return false;
      // Heard after the app's own listeners, which may put other words there. One of them may
      // keep the event from getting that far, so it is also noted on its way down.
      let seen;
      let text;
      const note = (event) => {
        seen = event;
      };
      const hear = (event) => {
        text = event.defaultPrevented
          ? (event.clipboardData?.getData("text/plain") ?? "")
          : selected();
      };
      window.addEventListener(name, note, true);
      window.addEventListener(name, hear);
      const ran = run.call(this, command, ...rest);
      window.removeEventListener(name, note, true);
      window.removeEventListener(name, hear);
      if (text === undefined) {
        // What the app put there instead cannot be read any more.
        if (seen?.defaultPrevented) return false;
        text = before;
      }
      if (!ran || !text) return ran;
      if (!fits(text)) return false;
      host.postMessage({ "talia/clipboard": text.toWellFormed(), "talia/command": true });
      return true;
    },
  });
})();
