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

- An agent's ask to move (`HandoffRequestCard`), among the thread's rows: the machines, a project
  where the server asks for one, "Move" and "Not now" (`threadHandoff.start` with the item's id,
  `.cancel`), each sent once; answered, or of a forked-from thread, it is one line.
  Beyond the web app, the card names the project the work goes into (the agent's or the one the
  server found) with a way to change it, since the server takes the agent's as it is, and shows the
  message that is sent there first. A refusal or lost answer is also a notice. The other projects
  are those the server offers and those of a machine this app is connected to.
- "Make it a normal thread" over a thread that came over a limited link (`threadHandoff.adopt`).
- A link with no answer is a warning that stays, as for Forget. Pairing the same server again says
  of every move, link, forget, answer on a card and taking over still under way that no answer
  will come, and keeps the staying warnings.

- A project on a second machine: "Add to another machine…" in the project settings, and "Add
  project and move" from the question and the card. It clones there and copies the ticked ignored
  files. A thread is not moved when one of them could not be copied.

Missing: the web's draft thread on that machine and held sends while files are copied, finding a
file in a list that was cut short, "Link and move" (getting the pairing code from a machine the app
is paired with, so the card lists only linked machines), linking back, linking several at once,
linking through another link, picking a project where the server offers none, taking unsent drafts
along, reading a moved thread over the link without being paired, following a moved thread by
itself ("Open on …" is pressed), file names in the question, adding over SSH, load balancing.

Surprised: settings is an overlay, so a dialog of a settings page has to be drawn inside it, or it
lies under the page and takes no keys.
