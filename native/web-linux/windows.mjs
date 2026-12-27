// Asks Chromium which texts for `window.open` make a window of its own and which a tab, and writes its answers to
// `windows.tsv`, by which `try-tabs` judges what `page.js` and the web engine make of the same texts:
//   PARTS_CHROME=<a whole Chromium, not the headless shell> node native/web-linux/windows.mjs
// Only this and nothing of the app starts one. A window has another number than the one it was opened from.
import { writeFileSync } from "node:fs";
import { setTimeout as delay } from "node:timers/promises";
import { openBrowser } from "../tools/parts-video/cdp.mjs";

const texts = [
  "", " ", ",", "=", " , = ,",
  "popup", "popup=1", "popup=yes", "popup=true", "popup=no", "popup=0", "popup=false", "popup=2", "popup=-1", "popup=+1", "popup=1px",
  "popup=px", "popup=0.9", "popup=99999999999", "popup=", "popup = 1", "popup=\t0", "POPUP", "PopUp=No", "popup,popup=0", "popup=0,popup",
  "popup=\v1", "popup=\u20031", "popup=\u00a01", "popup=\v\u3000-1", "popup=\u20291", "popup=\ufeff1", "menubar,toolbar,status,scrollbars,popup=\v1", "menubar,toolbar,status,scrollbars=\u00a01",
  "popup=0,width=300,height=200", "popup=0,resizable=no", "popup=0,menubar=no,toolbar=no", "popups", "popup;width=300", "pop up", "popu\u212a",
  "width=300,height=200", "width=300", "height=200", "width=0,height=0", "innerWidth=300", "innerheight=9", "width", "width=", "outerwidth=300",
  "left=0,top=0", "left=5", "top=5", "screenX=0", "screenY=0", "left=-1",
  "menubar", "menubar=no", "menubar=yes", "toolbar", "toolbar=no", "toolbar=yes", "location", "location=no", "location=yes", "status",
  "status=no", "status=yes", "scrollbars", "scrollbars=no", "scrollbars=yes", "resizable", "resizable=no", "resizable=yes", "resizable=1,scrollbars=1",
  "location=yes,menubar=yes,toolbar=yes,resizable=yes,scrollbars=yes,status=yes", "menubar,toolbar,status,scrollbars", "menubar,location,status,scrollbars",
  "menubar,toolbar,location=no,status,scrollbars", "menubar,toolbar,status,scrollbars,resizable=no", "menubar,toolbar,status,scrollbars,width=300,height=200",
  "menubar,toolbar,status", "menubar,toolbar,scrollbars", "toolbar,status,scrollbars", "menubar,status,scrollbars", "menubar,menubar=no,toolbar,status,scrollbars",
  "menubar=no,menubar,toolbar,status,scrollbars", "toolbar,toolbar=no,menubar,status,scrollbars", "menubar=true,toolbar=1,status=2,scrollbars=yes",
  "location=no,menubar=no,status=no,scrollbars=yes,resizable=yes", "toolbar=no,location=no,directories=no,status=no,menubar=no,scrollbars=yes,resizable=yes,width=780,height=410",
  "noopener", "noreferrer", "noopener,noreferrer", "noopener=0", "noopener=no", "NOOPENER", "noopener,popup", "noopener,width=300", "noopener,menubar=no",
  "noopener,noreferrer,scrollbars", "opener", "attributionsrc", "persistent", "alwaysOnTop", "dialog", "fullscreen", "fullscreen=no",
  "modal=yes", "anything", "anything=no", "_blank", "0", "1", "true", "null", "undefined", "menubar yes", "menubar\nno", "width=300 height=200", "\u00a0", "\u00e9",
];

const browser = await openBrowser();
let product;
const lines = [];
try {
  ({ product } = await browser.send("Browser.getVersion"));
  const { targetId } = await browser.send("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await browser.send("Target.attachToTarget", { targetId, flatten: true });
  const windowOf = async (id) => (await browser.send("Browser.getWindowForTarget", { targetId: id })).windowId;
  const pages = async () => (await browser.send("Target.getTargets")).targetInfos.filter((one) => one.type === "page").map((one) => one.targetId);
  const own = await windowOf(targetId);
  for (const text of texts) {
    const before = await pages();
    const expression = `void open("about:blank", "_blank", ${JSON.stringify(text)})`;
    const { exceptionDetails } = await browser.send("Runtime.evaluate", { expression, userGesture: true }, sessionId);
    if (exceptionDetails) throw new Error(exceptionDetails.text);
    let opened = [];
    for (let tries = 0; !opened.length; tries++) {
      if (tries > 100) throw new Error(`nothing is opened for ${JSON.stringify(text)}`);
      await delay(20);
      opened = (await pages()).filter((one) => !before.includes(one));
    }
    if (opened.length !== 1) throw new Error(`${opened.length} pages for ${text}`);
    lines.push(`${(await windowOf(opened[0])) === own ? 0 : 1}\t${encodeURIComponent(text)}`);
    await browser.send("Target.closeTarget", { targetId: opened[0] });
  }
} finally {
  // Also after a fault: it would go on for ever.
  await browser.close();
}
const file = new URL("windows.tsv", import.meta.url);
writeFileSync(file, `# ${product}, by windows.mjs: 1 for a window of its own, 0 for a tab, and the text.\n${lines.join("\n")}\n`);
console.log(`${product}: ${lines.length} texts, ${lines.filter((one) => one[0] === "0").length} are tabs`);
