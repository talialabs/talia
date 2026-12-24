# talia-feedback

The cards that ask a user to approve a report about T3 Code which an agent wrote for them (upstream's `FeedbackStore.ts` and `dispatchFeedbackRequestRecord`).

- `card.rs`: the internal command `feedback_request.record`, which shows a card and closes it.
- `submit.rs` (port `AgentFeedback`, for `t3_feedback`): upstream's `FeedbackService.submit`, with the filter of `talia-reports` (`scrub.rs`), `trace.rs` and `subject.rs`. A report nobody asked for is kept at once, not sent; one the user asked for is shown in a card first. Its answers are compared in talia-mcp (`wire/feedback-*.json`).
- `answer.rs`: `agentFeedback.answerRequest`. Decline closes the card. Send keeps the report in the table `agent_feedback`; the text of the conversation goes with it only if the user ticked that.
- `list.rs`: the newest 50 kept reports, read without writing, for `talia feedback list`.

## Not offered to agents

Upstream's card asks whether to send the report to the T3 team and says that it was sent, in words the unmodified web app has and talia cannot change. talia sends nothing to anybody, so a person pressing "Send" would be told something that does not happen. One constant, `AGENT_FEEDBACK_OFFERED` (`talia-kernel/src/ports.rs`), is therefore `false`:

- the capability `agentFeedback` is not announced, so the web app hides the Agent feedback setting and its entry in the settings search;
- `t3_feedback` is not in an agent's tool list, whatever the setting says; an agent that calls it all the same is told that it is not available here;
- `t3 sessions` and `get-config` say the mode is "off";
- a card still open in an imported database is closed with "Don't send"; "Send" keeps the report on this machine and the card ends as "Closed without sending" (`cancelled`), as before. Nothing is deleted;
- `talia feedback` and `talia feedback list` stay, say that a report is only kept on this machine, and take no notice of the setting, which their person cannot see.

For parity these are two differences: the capability, in steps that `parity/known.tsv` lists already, and the tool, which no scenario lists.

The crate, the scrubbing and the tests stay: set the constant to `true` once there is a place to send to. The tests switch it on for themselves.

**Nothing is sent.** talia has no telemetry, so an approved report stays on this machine, is stored as not sent, and its card says so ("cancelled"), as upstream's does with telemetry off. A report that an imported database has as sent, with its card still open, ends as sent.

`tests/upstream/record.sh` records upstream's own store, orchestrator and settings with telemetry off; `tests/it` replays the steps and compares errors, events and the stored report.

## What is missing

- The code of the tool call that failed last (`error_code`) is not kept.
- The card's traces and the event that shows it are not compared with upstream's.
- The `cause` that upstream adds to an error; it is in the log.
