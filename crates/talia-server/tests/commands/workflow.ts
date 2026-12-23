// The workflow of the recording: it waits until it is cancelled.
const { workflow, step } = T3;
export default workflow(
  "idle",
  { version: 1, payload: Schema.Struct({}) },
  Effect.fn(function* () {
    yield* step("wait", { returns: Schema.Void }, Effect.sleep("1 hour"));
  }),
);
