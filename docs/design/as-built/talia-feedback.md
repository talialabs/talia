# talia-feedback

The cards that ask a user to approve a report about T3 Code which an agent wrote for them (upstream's `FeedbackStore.ts` and `dispatchFeedbackRequestRecord`).

- `card.rs`: the internal command `feedback_request.record`, which shows a card and closes it.
- `submit.rs` (port `AgentFeedback`, for `t3_feedback`): upstream's `FeedbackService.submit`, with `scrub.rs`, `trace.rs` and `subject.rs`. A report nobody asked for is kept at once, not sent; one the user asked for is shown in a card first. Its answers are compared in talia-mcp (`wire/feedback-*.json`).
- `answer.rs`: `agentFeedback.answerRequest`. Decline closes the card. Send keeps the report in the table `agent_feedback`; the text of the conversation goes with it only if the user ticked that.

**Nothing is sent.** talia has no telemetry, so an approved report stays on this machine, is stored as not sent, and its card says so ("cancelled"), as upstream's does with telemetry off. A report that an imported database has as sent, with its card still open, ends as sent.

`tests/upstream/record.sh` records upstream's own store, orchestrator and settings with telemetry off; `tests/it` replays the steps and compares errors, events and the stored report.

## What is missing

- `t3 feedback` of the command line. The code of the tool call that failed last (`error_code`) is not kept.
- The card's traces and the event that shows it are not compared with upstream's.
- The `cause` that upstream adds to an error; it is in the log.
