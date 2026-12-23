# Pull request page against upstream: description, comments, reviews, conversations, writing

Upstream is `apps/web/src/components/pullRequest/*` (and `issue/`, `workItem/`) at the pin. Paths
are below `native/crates/app/src`. "Differs" means a person can do it, in another shape. Header,
checks, merge box, people and labels, the Code and Timeline tabs (`native-pulls.md`), the guide and
stacks are other builders'.

## Description

| Upstream | Ours | State |
|---|---|---|
| Markdown with its pictures and links | `pull_media_view.rs:44` | same |
| "No description provided." | `pull_description_view.rs` | same |
| Edit, save, cancel; a change on the host is shown first | `pull_edit_view.rs:164` | same |
| Reactions under it | `git_actions/pull.rs:253` | same |
| A long one is cut short, "Read more" / "Show less" | `pull_description_view.rs`: at 12 lines of the source, not at the room left; whole where a picture would be folded away | differs |
| Task boxes can be ticked | `app/pull_description.rs` (below) | differs |
| The section folds under its heading | `pull_description_view.rs` | same |
| "Attachments": its pictures and videos in a row, with captions | pictures only, clipped to the box, three a line | differs |

## Conversation

| Upstream | Ours | State |
|---|---|---|
| Heading with a count, "N change requests", "N unresolved" | `pull_talk_view.rs:388` | missing |
| Newest first, with a button for oldest first | always oldest first | differs |
| Filter: bot comments, resolved or dismissed, "N hidden" | all are shown | missing |
| Standing requests for changes pinned on top, "N threads below", "Re-requested" | | missing |
| Unresolved threads lead | by time only | missing |
| Ten newest, "Show N more conversations", "Show only 10" | all are shown | missing |
| Resolved, dismissed and bot talk folded at the end, with who spoke | | missing |
| A resolved thread is one closed row | `pull_comment_view.rs` | same |
| "No comments yet.", loading | `pull_talk_view.rs:400` | same |
| A read that failed offers "Retry" | the reason, `pull_talk_view.rs:394` | differs |
| "Only partially loaded" warning | | missing |
| A followed link to a comment opens and outlines it | only links into the diff | missing |

## A comment and a thread

| Upstream | Ours | State |
|---|---|---|
| Author's picture and name, how long ago, a link to the host | a letter for the picture, no link on the name, `pull_comment_view.rs` | differs |
| Review badge: approved, changes requested, dismissed, other states | `pull_comment_view.rs` | same |
| A review or bot entry is one line with a preview until opened | reviews; not bot comments | differs |
| File, line, "Outdated" | `pull_comment_view.rs` | same |
| A long comment is cut short, "Show full comment" | cut at 12 lines of the source, not at 240 points; whole where a picture would be folded away | differs |
| Edit one's own, kept when the host's changed | `pull_talk_view.rs:62` | same |
| Reactions | `pull_talk_view.rs:175` | same |
| "Add to chat" | `pull_ask_view.rs:74` | same |
| "Fix" hands a finding to an agent | `app/pull_comment.rs`; a thread goes as the chip of "Add to chat" | differs |
| Replies indented under the first remark | `pull_comment_view.rs` | same |
| Reply, Resolve, Unresolve | `pull_talk_view.rs:346` | same |
| "N more replies · View on host", load more | the link; no loading more here | differs |

## Writing

| Upstream | Ours | State |
|---|---|---|
| A floating button opens the composer, with the count of pending comments | a card at the end of Summary, `pull_talk_view.rs:439` | differs |
| Comment, Approve, Request changes | `pull_talk_view.rs:460` | same |
| Pending line comments counted and discarded | `pull_talk_view.rs:566` | same |
| Note that an approval does not count | `pull_talk_view.rs:516` | same |
| A comment or a review, as upstream decides | `app/pull_talk.rs:279` | same |
| Close or reopen with comment, close asks twice | `pull_talk_view.rs:555` | same |
| The field's hint says whether a summary is required | the shorter hint | differs |
| Command+Return sends, shown on the button | sends, not shown | differs |
| "@" and "#" completion, dictation | `comment_help_view.rs` | same |

## The issue page, where it shares these

| Upstream | Ours | State |
|---|---|---|
| Floating button and composer | `issues_view.rs:2142` | same |
| Dictation into the issue's comment | | missing |
| Internal note or reply to the customer | `issues_view.rs:2142` | same |

## Counts

44 parts: 22 same, 13 differ, 9 missing.

## Ticking a task box

It writes on the host. Here the description becomes a field while it is saved and the other
boxes wait for that; the web app ticks at once and takes several presses. A box is ticked
only in the body it was drawn from: where the host's body changed, or the save did not go
through, the host's is shown and the box is ticked again.
