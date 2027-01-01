# Questions before what cannot be taken back (native app)

Whether a held key, a second press of the key that asked, or a double click can answer them.

**Held key: none can be answered.** Rune presses nothing for a repeated key (Space, Return, the
default button). Only the app's own key handlers see repeats; three acted on Return and now do
not: a workflow's answer, the name field of "Publish repository", the commit chord.

**The rule for a new question:** "Cancel" takes the keyboard (in a dialog `.autofocus()`, in a line
of a page `opened` or `opened_in_pane`) and answers Return (`press_on_return`). A button that
confirms does not stand where the button that asked was; if it can, it takes no press until a
double click would be over. The shared `Question` (`crates/parts/README.md`, "Dialogs") does all of it:
take that. One that comes by itself says so there.

| Question | Keyboard goes to | Double click |
| --- | --- | --- |
| Use a reset credit | "Cancel" (tried) | misses (tried) |
| Switch branch with changes | "Cancel" (tried) | waits 0.5 s (tried; it switched before) |
| Remove a machine or a theme | "Cancel" (tried) | waits (tried) |
| Delete a saved view or a stashed prompt | "Cancel" (tried) | waits |
| Remove a side chat | "Keep" (tried) | asks again or misses |
| Delete, archive or unpin a thread | "Cancel" | the second is not heard |
| Delete its worktree; quit and lose changes: they come by themselves | "Keep worktree"; "Stay" | nothing is heard for 0.7 s, no key either |
| Delete a project | "Cancel" | confirm is on the other side; a quick second press at one place is not heard |
| Clean up now, reclaim the database, delete old tool calls, end a process | "Cancel" | waits |
| Clear or remove a browser profile | "Cancel" | waits |
| Remove a provider, usage source, text generator, linked machine | "Cancel" | waits |
| Delete an action, forget a tracker account | "Cancel" | waits |
| Retry many, restore defaults, rewind | "Cancel" | the second is not heard |
| Remove an MCP server, a secrets provider, a device host or a downloaded runtime, revoke access | "Cancel" (tried) | waits (tried) |
| Delete a scheduled task or workflow definition, cancel a run, rotate a webhook URL, sign out, quit with a definition not saved | "Cancel" | waits |
| Trust an SSH host: comes by itself | "Cancel" (tried) | nothing is heard for 0.7 s, no key either |
| Install an update, update another machine's desktop app | the button that does it, as in the web app: nothing is lost by it | waits |
| Close a terminal | "Cancel", the dialog's first stop (read in the code) | no wait |
| Merge, auto-merge, rebase, close with a comment (same button twice) | stays on the button, so a second Space answers, as meant | waits 0.7 s |

A question goes with the page it was asked on: it does not come back with the page. The one about a
theme says that only its JSON file brings it back. The web app says "anytime", which is not true of a
theme made in the app and never exported.

Without a question, one press does it: stop a turn, "Remove connection" of a sign-in, "Submit
review".

A "no wait" dialog is answered by a double click only if the button that opened it lies where the
confirming button appears. That was not tried.
