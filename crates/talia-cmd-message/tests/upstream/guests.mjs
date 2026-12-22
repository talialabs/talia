// What the owner's sending of a guest's message is compared on.
import { auto, finished, message, other, running, send, thread } from "./cases.mjs";

const share = {
  shareId: "share-one", host: "guest.example.org", expiresAt: "1970-01-02T00:00:00.000Z",
};
const step = (type, over = {}) => other(type, { commandId: `command:guest:${type}`, ...over });
const joined = [
  ...thread,
  step("thread.guest-share.open", share),
  step("thread.guest-share.redeem", { shareId: "share-one", guestName: "Ada" }),
];
const attachments = [{ type: "file", id: "file-one", name: "notes.txt", mimeType: "text/plain", sizeBytes: 5 }];
const submit = (over) =>
  step("thread.guest-message.submit", {
    shareId: "share-one", guestMessageId: "guest-message:1", text: "/compact please", ...over,
  });
const guestMessageId = "guest-message:1";
const claimed = {
  version: 1, records: [], guest: { guestMessageId: "guest-message:9", name: "Eve", text: "Hello" },
};

export default [
  ["guest-send", [...joined, submit()], { guestMessageId }],
  ["guest-send-own-words", [...joined, submit()], { guestMessageId, text: "Other words", context: claimed }],
  ["guest-send-files", [...joined, submit({ text: "", attachments })], { guestMessageId, attachments }],
  ["guest-send-running", [...joined, ...running(1), submit()], { guestMessageId, ...auto }],
  ["guest-send-queued", [...joined, ...running(1), submit()], { guestMessageId, dispatchMode: { type: "queue_after_active" } }],
  ["guest-send-finished", [...joined, ...finished(1), submit()], { guestMessageId }],
  ["guest-send-settled", [...joined, ...finished(1), submit(), step("thread.settle")], { guestMessageId }],
  ["guest-send-twice", [...joined, submit(), send(1, { guestMessageId })], { guestMessageId }],
  ["guest-send-unknown", joined, { guestMessageId }],
  ["guest-send-closed", [...joined, submit(), step("thread.guest-share.close")], { guestMessageId }],
  ["guest-send-expired", [...joined, submit(), { advance: 172_800_000 }], { guestMessageId }],
  ["guest-claimed", thread, { context: claimed }],
].map(([name, prepare, over]) => ({ name, prepare, command: message(2, over) }));
