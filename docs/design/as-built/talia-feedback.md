# talia-feedback

The cards that ask a user to approve a report about T3 Code which an agent wrote for them (upstream's `FeedbackStore.ts` and `dispatchFeedbackRequestRecord`).

- `card.rs`: the internal command `feedback_request.record`, which shows a card and closes it.
- `answer.rs`: `agentFeedback.answerRequest`. Decline closes the card. Send keeps the report in the table `agent_feedback`; the text of the conversation goes with it only if the user ticked that.

**Nothing is sent.** talia has no telemetry, so an approved report stays on this machine, is stored as not sent, and its card says so ("cancelled"), as upstream's does with telemetry off. A report that an imported database has as sent, with its card still open, ends as sent.

`tests/upstream/record.sh` records upstream's own store, orchestrator and settings with telemetry off; `tests/it` replays the steps and compares errors, events and the stored report.

## What is missing

- The agent's tool `t3_feedback` and `t3 feedback`, so talia never makes a card: they come with a database of T3 Code. The setting for it is not shown in the app either, as `capabilities.agentFeedback` is not announced.
- The `cause` that upstream adds to an error; it is in the log.
