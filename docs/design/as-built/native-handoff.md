# Native app: continuing a thread on a linked machine

What exists (web: `ThreadHandoffDialog`, `ThreadHandoffBanner`, `LinkedEnvironmentsSettings`):

- "Continue on another machine…" in a thread's menu, where the server offers linked machines. The
  question shows the branch, the uncommitted changes, the machines with why one cannot take the
  thread, and a project choice where the server asks for one (`useHandoffProject`, also for the
  card): what the server offers, then every project this app knows of on that machine. So a thread
  whose repository has no remote address, or is not there, still moves. Where the app is not paired
  with that machine it says to connect to it. `threadHandoff.options`,
  `vcs.refreshStatus`, `threadHandoff.start` (sent once).
- The notice over the message field: waiting (Keep it here), moving, continues there (Open on it,
  where this app is paired with that machine), failed (Try again, Dismiss). The message field
  sends nothing while the thread moves or once it has left.
- Settings, "Linked machines": `peerLinks.list` with each link's state, access and addresses.
  "Link a machine" (address, the other machine's pairing code, what agents may do there) and
  "Forget" after a question (`peerLinks.link`, `.unlink`, sent once), where the session holds
  `access:write` (not shown until that is known). The code is in the open dialog only, masked:
  another address, sending, leaving the page or putting the server aside takes it out of the
  field, and a call's `Debug` hides it. A forget that may have left a session alive says so, with
  the name it is listed under there, until put away. The question names a thread on its way
  there, where the app knows of one. An open page asks for its list again on a new connection.

- A request that was sent and not answered is not called a failure. Move waits until the branch
  and the changes are read (`localOnly`). The project the server found is sent with the start and
  named where this app has opened that machine. A session without `orchestration:operate` is not
  offered the entry.

- An agent's ask to move (`HandoffRequestCard`) is team 1's card: `handoff_card.rs`,
  `app/handoff_request.rs`, `client/src/handoff_request.rs`. It also shows the message that is
  sent there first, names the project the agent chose and lets it be changed (from what the
  server offers and what this app knows of on that machine), and offers "Add project and move".
  What goes on for a card (adding, an answer on its way, why it failed) is kept per server, not
  per pane, so it is there when the thread is come back to. A refused or lost answer is also a
  notice that stays.
- "Make it a normal thread" over a thread that came over a limited link (`threadHandoff.adopt`).
  A move asked here that arrives is taken over by itself when the app is connected to that machine.
- "Link and move" on the card links a machine the app is connected to, with a code made there, and
  then moves (`app/handoff_link.rs`).
- A link with no answer is a warning that stays, as for Forget. Pairing the same server again says
  of every move, card's answer, link, forget and taking over still under
  way that no answer will come, and keeps the staying warnings.

- A project on a second machine: "Add to another machine…" in the project settings, and "Add
  project and move" from the question and the card. It clones there and copies the ticked ignored
  files. A thread is not moved when one of them could not be copied.

Missing: the web's draft thread on that machine and held sends while files are copied, finding a
file in a list that was cut short, linking back, linking several at once, linking through another
link, taking unsent drafts along, reading a moved
thread over the link without being paired, following a moved thread by itself ("Open on …" is
pressed), file names in the question.

Surprised: settings is an overlay, so a dialog of a settings page has to be drawn inside it, or it
lies under the page and takes no keys.

Known, as upstream: a project opened through a linked folder (on a Mac, anything below `/var` or
`/tmp`) is added on the other machine at its repository's top, not at its subfolder.
