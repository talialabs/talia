# Native app: continuing a thread on a linked machine

What exists (web: `ThreadHandoffDialog`, `ThreadHandoffBanner`, `LinkedEnvironmentsSettings`):

- "Continue on another machine…" in a thread's menu, where the server offers linked machines. The
  question shows the branch, the uncommitted changes, the machines with why one cannot take the
  thread, and a project choice where the server asks for one. `threadHandoff.options`,
  `vcs.refreshStatus`, `threadHandoff.start` (sent once).
- The notice over the message field: waiting (Keep it here), moving, continues there (Open on it,
  where this app is paired with that machine), failed (Try again, Dismiss). The message field
  sends nothing while the thread moves or once it has left.
- Settings, "Linked machines": `peerLinks.list` with each link's state, access and addresses.

Missing: linking and forgetting a machine, "Add project and move", "Make it a normal thread"
(`threadHandoff.adopt`), the agent's request card, taking unsent drafts along, reading a moved
thread over the link without being paired, adding over SSH, load balancing.
