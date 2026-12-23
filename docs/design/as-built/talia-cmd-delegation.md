# talia-cmd-delegation (T30a)

An agent hands work to a child thread and hears of its result.

## What exists

- **Commands** (`request.rs`, `wake.rs`): `delegated_task.request`, `.wake-policy`, `.completion-delivery.acknowledge`, `.completion-delivery.dispose` and `notification.delivery.accept`.
- **The result** (`hooks.rs`, `complete.rs`, `plan.rs`, `offer.rs`, `settle.rs`): when a child's run ends, its task gets the result under the parent's lock. The parent is woken by a message of its own, at most one at a time for the tasks of one run (the "cohort"). What finishes meanwhile goes into the next one. A wake counts as read when its run ends; when its turn is restarted with another message (`DelegationHooks::wake_landed`); or when the agent takes it into a running turn. One whose agent never got the prompt is sent again after 5 and after 30 seconds, then given up. One that was cancelled, or taken into a turn and dropped unread, is sent again at once. After Stop none is.
- **After a restart** (`recover.rs`): in `Phase::RecoverDelegatedTasks`, after `talia-recovery` has ended what was cut off, every child whose end the parent has not heard of gives its result, and every wake that nobody read is settled: sent again when its turn was cut off, counted as read when its run ended. A child that `provider-runtime.continue` goes on with has no result yet. `DelegationHooks::recover` does the same for one thread when a late checkpoint capture or a continuation ends.
- **A child that asks** (`questions.rs`): the parent is told of an open question of a child in a message of its own. It is withdrawn when the question closes or the task ends, and the queue drops one that comes too late. The message names the tool `t3_pending_request` of `talia-mcp`.
- **Follow-ups** (`followup.rs`, `DelegationHooks::message_sent`): a message to a child that has given its result, from a person or an agent, is a new task of the parent, which is woken by the answer.
- **Stop** (`disposal.rs`, `stop.rs`): `DelegationHooks::parent_stopped` drops the results a stopped thread waits for, in the same commit. The effect `delegated-tasks.stop` then stops the children. An agent's Stop (`t3_thread_interrupt`) has no such effect: the same walk runs beside it under the agent's modes, in a task of its own, since the agent may be one of the helpers.
- **A shared answer** (`share.rs`): when the wake that told of it is stopped, or deleted while it waits (`DelegationHooks::wake_deleted`, `talia-cmd-message`), the next task of a linked environment with that answer tells of it.
- **The agents' tools** (`tools/`): the kernel's `DelegatedTasks`, which talia-mcp serves as `delegate_task`, `task_status` and `task_cancel`, and what `create_threads` asks for each new thread (`created_thread`).
- **Models of the parent's folder** (`tools/folder.rs`): `orchestrator_capabilities` scans the folder for agents that have not (all of them on `refresh`), and a target is resolved with what the folder's own config adds, also a launched thread's (in the folder it will run in). `refresh` also checks every configured agent again, one that was disabled or not installed too.
- **A worktree for the child** (`isolation: "worktree"`): `WorktreeLaunches::base_of_child` (`talia-vcs`) says what to start from and `child_repositories` which repositories to name past the eight a worktree gets by default, the command commits the child's run as "preparing", and `RunPreparations::prepare_run` (`talia-launch`) makes the worktree and starts the run.

- **A task in a linked environment** (`tools/remote.rs`): `target.environmentId` launches the thread there and records the task here with `remoteChild` instead of a child thread. `RemoteTasks` (`talia-peers`) follows it; `task_status` and `task_cancel` ask it.

## Proof

`tests/upstream/*.mjs` are cases for `tools/upstream-decide`: upstream's orchestrator, or its `OrchestratorMcpService`, decides on a prepared database. The tests load the same tables, run the same command and compare events, effects and answers. `talia-server`'s `first_turn::delegated` has the scripted `claude` call the tool on the real `/mcp`, and be woken.

## Missing

- Upstream's refresh of the catalog also drops its caches of model lists; here the folder is scanned afresh and nothing more.
- Groups of tasks (T30b).
- The two refusals of `base_of_child` about the parent's commit were read in upstream's code, not compared with a recording. No test has a parent that is itself in a worktree.

## What surprised

- A wake whose turn a restart cut off is sent again at once, also when that turn itself goes on. The agent then reads the same result twice. Upstream does this (`recover-wake-continues`).
- A wake that still waits in the queue when the server ends is held at the next start, like all that is queued. Only a turn of the parent that completes frees it (`hold-released` in `talia-cmd-queue`), so the result stays away from an idle parent until somebody writes to it. Upstream does exactly this (`recover-wake-queued`). It takes a server that ends between the checkpoint of the parent's turn and the start of the next one, or a queue that waits for another reason.
- A call that waits may answer before the parent's task has its result, so `resultContextTransferId` can be `null`. Upstream reads again on the child's events too, and answers early in the same way.
- A task whose parent waits in the call starts with the wake policy `settled_only`. It becomes `always` only when the wait ends without a result, also when the agent gives up on the call. So `delegate_task` works on in a task of its own after the call is dropped.
- With `always`, a result that comes while the parent works on something else is read in that turn. With `settled_only` it waits as a queued run.
- Repeating a call with its `clientRequestId` answers from the stored events of the first one, before its arguments are checked again.
