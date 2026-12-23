// Audio attached to a message: what Codex is given of it, on a model that hears
// and on one that does not, and into a turn that runs.
import { createProject, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

/** A WAV whose every byte is ASCII, so that it goes up as text: 8-bit silence at 11025 Hz. */
const WAV = Buffer.from([
  ...Buffer.from("RIFF"), 68, 0, 0, 0, ...Buffer.from("WAVEfmt "),
  16, 0, 0, 0, 1, 0, 1, 0, 0x11, 0x2b, 0, 0, 0x11, 0x2b, 0, 0, 1, 0, 8, 0,
  ...Buffer.from("data"), 32, 0, 0, 0, ...Array(32).fill(64),
]).toString("latin1");

async function upload(t, name, file, mimeType, body) {
  const made = await t.call(`an address for ${name}`, "attachments.createUploadUrl", {
    type: "file",
    name: file,
    mimeType,
    sizeBytes: body.length,
  });
  const { attachmentId, relativeUrl } = made.exit.value;
  await t.http(`upload ${name}`, { method: "POST", path: relativeUrl, body });
  return { type: "file", id: attachmentId, name: file, mimeType, sizeBytes: body.length };
}

export default {
  title: "audio attached for codex",
  priority: 1,
  codex: true,
  async run(t) {
    await t.connect();
    const projectId = await createProject(t);
    const thread = async (name, model, text, attachments) => {
      const threadId = t.id(`thread-${name}`);
      await t.call(`launch ${name}`, "orchestration.launchThread", {
        commandId: t.id(`launch-${name}`),
        creationSource: "web",
        threadId,
        projectId,
        title: name,
        modelSelection: { ...t.model, model },
        runtimeMode: "full-access",
        interactionMode: "default",
        workspaceStrategy: { type: "root" },
      });
      // Watched before the message, so that both servers have as far to tell.
      await t.settle();
      const watched = await watchThread(t, threadId);
      await sendMessage(t, threadId, name, text, { attachments });
      await turnEnds(watched, "completed", 1);
      await t.settle();
      return [threadId, watched];
    };

    const note = await upload(t, "a note", "note.WAV", "audio/wav", WAV);
    const fake = await upload(t, "a fake", "fake.mp3", "audio/mpeg", "not a recording at all");
    const [, deaf] = await thread("deaf", t.model.model, "PARITY hello", [note]);
    await deaf.close();
    const spoken = await upload(t, "a spoken note", "spoken.wav", "application/octet-stream", WAV);
    const [hearing, watched] = await thread("hearing", "gpt-parity-mini", "PARITY hello", [spoken, fake]);
    await sendMessage(t, hearing, "only", "", { attachments: [await upload(t, "one more", "more.wav", "audio/wav", WAV)] });
    await turnEnds(watched, "completed", 2);
    await t.settle();
    await sendMessage(t, hearing, "steered", "PARITY STEER me");
    await watched.waitFor((item) => JSON.stringify(item).includes("Waiting for more."), "the reply so far");
    await t.settle();
    await sendMessage(t, hearing, "steer", "listen", { attachments: [await upload(t, "into the turn", "into.wav", "audio/wav", WAV)] });
    await turnEnds(watched, "completed", 3);
    await t.settle();
    await watched.close();
    const given = t.codexLog().filter(({ method }) => method === "turn/start" || method === "turn/steer");
    t.record("what codex was given", given.map(({ method, params }) => ({ method, input: params.input })));
  },
};
