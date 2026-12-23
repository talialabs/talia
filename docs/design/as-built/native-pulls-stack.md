# Stacks of pull requests in the native app, against the web

Compared with the web's components at the pinned upstream. "Card" is the app's
"Stack" card on a pull request's page, which stands for the web's stack menu.

| Web | Line | App |
| --- | --- | --- |
| StackGroup | Layers of one stack fold into one row of the list, with a chain of layer dots | same (`pull_stack_list*.rs`, held against the web's own code) |
| StackGroup | The row sums the diff and shows the worst layer's state | same; on the first line, where the app's rows have it |
| StackGroup | The chevron shows on hover while folded | differs: it always shows |
| StackGroup | A per-layer breakdown on hovering the summed diff | missing |
| StackGroup | Opened, it lists the layers on a rail | same |
| StackPopover | "2/3" on a list row opens the stack without leaving the list | same |
| StackPopover | "Loading stack…", "no longer in a stack" inside it | same, and a failed read says why, with a retry |
| StackHeader | "Stack" and the number of pull requests | same |
| StackHeader | "#9" before the stack is read | differs: the card appears once read |
| StackHeader | "May be stale" / "Refreshing…" | differs: a line under the layers, with a retry |
| StackHeader | A close button | differs: a card has nothing to close |
| StackLayers | Top layer first, the shown one marked | same |
| StackLayers | A press opens that layer | differs: not on the page of all pull requests |
| StackLayers | The base branch at the foot | same |
| StackLayers | "Synced 5m ago" | same; changes as the server is heard from |
| StackLayerContent | State icon on a rail | same |
| StackLayerContent | Title (else branch), number, branch | same |
| StackLayerContent | "This PR" / "This MR", "Merged", "Closed", "Draft" | same |
| StackLayerContent | Compact rows in the question | differs: also the state and the commit that is sent |
| StackMenu | A "2/3" button in the panel's head opens it | differs: the card is always there |
| StackMenu | "Merge stack (n)", "Auto-merge stack (n)", "Cancel stack auto-merge", "Rebase stack" | same |
| StackMenu | A "Merge stack" button in the readiness card | differs: only in the card |
| StackMenu | "Resolve the conflicts with main before merging." | same; the buttons are hidden, not dimmed |
| StackMenu | "Every layer being merged must be open and ready for review." | same |
| StackMenu | The question's title, description and buttons | same |
| StackMenu | Toasts and their words | same |
| StackMenu | Sends at once after the yes | differs: reads again first, and asks again on a change |
| StackMenu | What became of each layer, and why it stopped | more: the web has a toast only |
| ThreadPullRequestsPanel | Chains indented by depth | same (`thread_pulls_view.rs`) |
| ThreadPullRequestsPanel | Stack size with its sentence | same |
| ThreadPullRequestsPanel | "synced 5m ago" in the foot | same |

On the page of all pull requests no window has been looked at: the folded row
and the "2/3" list are tried by the tests that drive the app's elements
(`tests/it/pull_stack_list.rs`), and there is no picture of them yet.
