# talia-launch-slots

Holds delegated tasks back while the account they would run on cannot take
them. Upstream: `orchestration-v2/DelegateLaunches.ts`; its callers
`EffectWorker.ts:1001-1283`, `ProviderTurnStartService.ts:761, 1576,
3674-3795`, `RunExecutionService.ts:2030-2070, 2299, 2388, 2716-2730`,
`ProviderRuntimeRecoveryService.ts:1137-1164`, and the claim filter in
`EffectOutbox.ts:438-500`.

## The path of a delegated task

1. A run of a delegated thread that an *agent* asked for is stored as
   `starting`, with an effect `provider-turn.start`. A person's message in the
   same thread never waits.
2. A worker claims the effect. With two places left in the lane it leaves out
   tasks of a model that is at its limit or already has a start waiting; with
   one left it takes no delegated task at all.
3. The start **asks for a slot** (`acquire`) before it touches the folder or
   git. It gives its worker place back at once, so other threads go on, and
   keeps only its room in the lane.
4. The dispatcher **grants** slots: a retry first, then one per parent in turn.
   At most 19 unaccepted starts, in all and per account; one per folder.
5. Right before the baseline the start asks whether the slot is still good
   (`valid`). If not (a limit came, the login changed), it goes back into the
   queue in its old place (`retry`).
6. The slot **comes back** when the agent accepted the prompt (it then counts
   as a recent launch for 30 s), when the run ended, or when the start is
   dropped for any reason.

What a client sees meanwhile: the run stays `starting`. No event is written.

- **Stop** cancels the effect, the start is dropped, its place in the queue
  goes with it.
- **Restart**: the row is still `running`, so recovery sends the prompt again
  (`command:restart-resend:`). While such a resend waits its row says attempt
  0, so that waiting does not use up the two resends of a prompt.

## Three things that hold an account back

An account is a login, not an instance: instances with the same credentials
share one, OpenCode has one per upstream provider.

| | from | effect |
| --- | --- | --- |
| pressure | "overloaded", 429, 529, a retry the agent announces | nothing until the retry is due, then few at a time (recent launches − 2, at most 23), spaced by 2 s / limit; one more per success, one step down at most every 30 s |
| quota | a usage limit of the account | nothing until the reset, or until a later reading shows room |
| model | a usage limit of one model | the same, for that model only |

At the start of the server nobody knows whether a stored limit still holds. For
each thread whose last run failed on one the account waits up to 30 s for the
first reading, and then starts one task at a time until something is known.

## Shape

- `state.rs`: all of the above as plain functions of the time. No locks, no async.
- `usage.rs`: what a reading of the limits says (`shared/usageLimits.ts`).
- `service.rs`: the lock, the dispatcher task, the waiting.
- Kernel: `DelegateLaunches`, `Admission`, `LaunchSlot` (ports);
  `EffectHandler::execute_in_slot`, `Outbox::{claim_filtered,
  next_due_filtered, set_resend_waiting}`, `ProviderSnapshots::{usage,
  changes}`, `SignInGate::credentials`. All have defaults.
