// A guest link from the owner's click to its end, and what the page of the guest asks: with the
// right link and with wrong ones. No tunnel runs. The scenario sends the server what a tunnel would
// hand on, and a stand-in for `cloudflared` says that the public name leads here.
import { writeFileSync } from "node:fs";
import { join } from "node:path";

import { eventOf, openThread, runIs, sendMessage, turnEnds } from "./shared/flows.mjs";

const HOST = "guests.example.org";
/** The first bytes of a picture. Its size is not in them: talia does not note the size of a picture in a message yet. */
const PNG = Buffer.from("89504e470d0a1a0a0000000d49484452", "hex");

export default {
  title: "a guest link and what its guest may do",
  priority: 3,
  settings: { guestSharingEnabled: true },
  tunnel: HOST,
  async run(t) {
    /** As it comes out of the tunnel. */
    const via = { "cf-ray": "0-XXX", "cf-connecting-ip": "198.51.100.7", "x-forwarded-proto": "https" };
    const guest = { share: "", cookie: "" };
    const ask = (label, method, route, { body, headers = {}, share = guest.share, cookie = guest.cookie } = {}) => {
      const [path, query = ""] = route.split("?");
      const parameters = new URLSearchParams(query);
      if (share) parameters.set("share", share);
      const search = parameters.size > 0 ? `?${parameters}` : "";
      return t.http(label, {
        method,
        path: `/api/guest/${path}${search}`,
        rows: [`http:${method} /api/guest/${path}`],
        auth: false,
        headers: { ...via, ...(cookie ? { cookie } : {}), ...headers },
        body,
      });
    };
    const get = (label, route, options) => ask(label, "GET", route, options);
    const says = (label, text, options) => ask(label, "POST", "messages", { ...options, body: { shareId: guest.share, text } });
    const redeem = (label, credential, name) =>
      ask(label, "POST", "redeem", { share: "", cookie: "", body: { credential, name } });
    const attaches = (label, name, type, content, text = "") => {
      const part = (rest, value) => `--part\r\nContent-Disposition: form-data; name=${rest}\r\n\r\n${value}\r\n`;
      const body =
        part('"shareId"', guest.share) +
        part('"text"', text) +
        part(`"file"; filename="${name}"\r\nContent-Type: ${type}`, content);
      const headers = { "content-type": "multipart/form-data; boundary=part" };
      return ask(label, "POST", "messages", { headers, body: `${body}--part--\r\n` });
    };
    const watch = async (options = "") =>
      t.events({ path: `/api/guest/stream?share=${guest.share}${options}`, headers: { ...via, cookie: guest.cookie } });
    /** The answer to a click on "Create link", its secrets known as such to the comparison. */
    const create = async (label, threadId) => {
      const made = await t.call(label, "guestShare.create", { threadId }, { recorded: false });
      if (!made.ok) throw new Error(`no guest link: ${JSON.stringify(made.exit)}`);
      const { url, share } = made.value;
      const credential = url.split("#")[1];
      t.record(`${label}: its secrets`, [{ secret: share.id }, { secret: credential.split(".")[1] }]);
      t.record(label, made.value, { rows: ["rpc:guestShare.create"] });
      return { id: share.id, credential };
    };
    /** Joins as `name`, and is that guest from now on. */
    const join_ = async (label, { id, credential }, name) => {
      const joined = await redeem(label, credential, name);
      guest.share = id;
      guest.cookie = joined.cookies.map(({ name: key, secret }) => `${key}=${secret}`).join("; ");
    };
    const viewWith = (count, status) => (event) =>
      event.type === "view" && event.view.messages.filter((message) => message.status === status).length === count;

    await t.connect();
    const { threadId, thread } = await openThread(t);
    /** Until a run and the checkpoint after it are stored. */
    const over = async (ordinal) => {
      await turnEnds(thread, "completed", ordinal);
      const taken = (item) => eventOf("checkpoint.captured")(item) && item.event.runId?.endsWith(`:ordinal:${ordinal}`);
      await thread.waitFor(taken, `the checkpoint of run ${ordinal}`);
    };
    writeFileSync(join(t.project, "shown.png"), PNG);
    writeFileSync(join(t.project, "secret.png"), PNG);
    await sendMessage(t, threadId, "log", "PARITY LOG");
    await over(1);
    await sendMessage(t, threadId, "hello", `PARITY SAY Look: ![shown](${join(t.project, "shown.png")})`);
    await over(2);

    // The tunnel is there a moment after the start: until then no thread has a link.
    const unavailable = async () => {
      const asked = await t.call("", "guestShare.create", { threadId: t.id("nobody") }, { recorded: false });
      return JSON.stringify(asked.exit).includes("connect_unavailable");
    };
    for (let tries = 0; tries < 100 && (await unavailable()); tries += 1) await t.settle(200);
    await t.call("a link for no thread", "guestShare.create", { threadId: t.id("nobody") });

    const first = await create("the link", threadId);
    await redeem("a link that was never made", `${first.id}.AAAAAAAAAAAAAAAAAAAAAA`, "Ada");
    await redeem("half a link", first.id, "Ada");
    await redeem("no name", first.credential, "   ");
    await redeem("a name of nothing but signs", first.credential, "\u202e\u0007");
    await redeem("a long name", first.credential, "x".repeat(41));
    await ask("no words at all", "POST", "redeem", { share: "", cookie: "", body: "{" });
    await get("before joining", "session", { share: first.id });
    await redeem("a name with a sign in it", first.credential, "Ada\u202e Guest");
    await join_("join", first, "  Ada  Guest ");
    await redeem("the link again", first.credential, "Eve");
    await get("the session", "session");
    await get("the session of another share", "session", { share: "AAAAAAAAAAAAAAAAAAAAAA" });
    await get("without the name of the share", "session", { share: "" });

    // What the thread shows.
    const picture = `media?path=${encodeURIComponent(join(t.project, "shown.png"))}`;
    await get("a picture before its reply was sent", picture);
    const plain = await watch();
    const snapshot = (event) => event.type === "thread" && event.item.kind === "snapshot";
    t.record("the view", await plain.waitFor((event) => event.type === "view", "the view"), {
      rows: ["http:GET /api/guest/stream"],
    });
    t.record("the thread", (await plain.waitFor(snapshot, "the thread")).item);
    const headers = { ...plain.headers };
    for (const name of ["date", "connection", "keep-alive", "transfer-encoding"]) delete headers[name];
    t.record("the stream's headers", headers);
    const compact = "&compactTurnItems=1&dedupeBodies=1&compactIds=1&textDeltas=1&compactItemBodies=1&pruneOffWindowMessages=1";
    const page = await watch(compact);
    t.record("the thread as the page asks for it", (await page.waitFor(snapshot, "the thread")).item);
    await page.close();
    await get("a picture a reply shows", picture);
    await get("a picture no reply shows", `media?path=${encodeURIComponent(join(t.project, "secret.png"))}`);
    await get("a file that is no picture", `media?path=${encodeURIComponent(join(t.project, "README.md"))}`);
    const rows = (await plain.waitFor(snapshot)).item.projection.visibleTurnItems.map((row) => row.item);
    const command = rows.find((item) => item.type === "command_execution");
    if (!command) throw new Error("the thread shows no command");
    await get("a command", `item?item=${encodeURIComponent(command.id)}`);
    await get("an item of nobody", "item?item=nobody");
    await get("no item", "item");
    await get("what a command printed", `command-output?item=${encodeURIComponent(command.id)}`);
    await get("a page that is none", `render?item=${encodeURIComponent(command.id)}`);
    await get("history without a place", "history");
    await get("history from a wrong place", "history?cursor=nowhere");

    // What a guest sends waits for the owner.
    await says("a message", "Hello from Ada");
    await attaches("a file", "notes ü.txt", "text/plain", "my notes");
    await attaches("a picture that is none", "a.png", "image/png", "<html></html>");
    await attaches("a file of no kind", "a.bin", "application/octet-stream", "\u0000\u0001\u0002");
    await says("nothing", "   ");
    await says("too much", "x".repeat(4001));
    await ask("a message for another share", "POST", "messages", { body: { shareId: "other", text: "hello" } });
    await says("a third message", "three");
    await says("a fourth message", "four");
    const waiting = await plain.waitFor(viewWith(3, "pending"), "three messages");
    t.record("the view with three messages", waiting);
    const [hello, file] = waiting.view.messages;
    const notes = file.attachments[0].id;
    await get("the guest's file", `attachment?id=${encodeURIComponent(notes)}`);
    await get("a file of nobody", "attachment?id=nobody");

    await sendMessage(t, threadId, "guest", "Hello from Ada", { guestMessageId: hello.id });
    await over(3);
    await t.dispatch("dismiss the file", {
      type: "thread.guest-message.dismiss",
      commandId: t.id("dismiss"),
      threadId,
      guestMessageId: file.id,
    });
    t.record("the view with answers", await plain.waitFor((event) => viewWith(1, "sent")(event) && viewWith(1, "dismissed")(event)));
    await get("the dismissed file", `attachment?id=${encodeURIComponent(notes)}`);
    const live = plain.items.filter((event) => event.type === "thread").map((event) => event.item);
    t.record("what the guest hears of the run", [...new Set(live.filter((item) => item.kind === "event").map((item) => item.event.type))].sort());
    t.record("how the run ended", live.find(runIs("completed", 3))?.event.payload ?? null);

    // A second link ends the first, once no message waits, and closing it ends that.
    await t.call("another link over a waiting message", "guestShare.create", { threadId });
    await t.dispatch("dismiss the last message", {
      type: "thread.guest-message.dismiss",
      commandId: t.id("dismiss-last"),
      threadId,
      guestMessageId: waiting.view.messages[2].id,
    });
    const second = await create("another link", threadId);
    t.record("the end of the first", await plain.waitFor((event) => event.type === "ended", "the end"));
    await get("the session of the first", "session");
    await redeem("the first link", first.credential, "Ada");
    await join_("join the second", second, "Eve");
    const last = await watch();
    await last.waitFor(snapshot, "the thread");
    await t.dispatch("close the link", { type: "thread.guest-share.close", commandId: t.id("close"), threadId });
    t.record("the end of the second", await last.waitFor((event) => event.type === "ended", "the end"));
    await says("a late message", "hello?");
    await get("a late look", "stream");
    await thread.waitFor(eventOf("thread.guest-share-updated"), "the share's event");
    await thread.close();
  },
};
