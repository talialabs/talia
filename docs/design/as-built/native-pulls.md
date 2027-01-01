# Pull request pages against upstream: list, Code tab, Timeline tab

Upstream is `apps/web/src/components/pullRequest/*` at the pin. Paths are below
`native/crates/app/src`. "Differs" means a person can do it, in another shape.
The other parts of the page (summary, header, checks, merge box, guide, stacks)
and the words and narrow layout of a row are other builders'.

The open page is read again by itself (`app/commits/pulls/watch.rs`, the server's word in
`client/src/pull_refresh.rs`) at the web app's times; docs/design/as-built/refreshing.md has them,
and what is still different. Such a read never empties the page, never says that it failed, and
leaves a question a button asks alone unless something changed. It does not make the server forget
what it holds (`pullRequests.invalidate`), as a press of Refresh does.

The lists of pull requests and of issues are read again by themselves too (`app/lists_watch.rs`), as
quietly: no "Loading", no error, and a row's question stays when the answer is the same. The issues
are read as far down as "Load more" had gone, and shown when all of that is there; a press of "Load
more" ends such a read. The pull requests of several pages are read again as one longer page, as in
T3 Code, of 500 at the most, and the pages stay until it is there. A repository or a tracker that
the server could not read stands in its answer with its error in place of its rows, there too: that
is an answer, and is shown.

A field of the page finds its text by the pane it is drawn in, not by the pane with the keyboard:
with two pages beside each other the words went to the other pull request (322).

## List

| Upstream | Ours | State |
|---|---|---|
| Search field, sends after a pause | `pulls_view.rs` | same |
| Enter on a pasted pull request address or checkout command opens it | `app/pulls/rest.rs` | same |
| Forge menu | `pull_review_view.rs` | same |
| Server menu | the window is one machine's | differs |
| Sort menu | `pulls_view.rs` | same |
| Filters: state, involvement, draft, review, checks, author, labels, project | `pulls_view.rs` | same |
| Saved views | `saved_views_view.rs` | same |
| Choices kept across starts | `app/pulls.rs` | same |
| Refresh | `app/pulls.rs` | same |
| Groups with counts: "Needs you" first (own to fix, own ready, waiting for my review), Authored and Others hold the rest | `client/src/pull_need.rs`, `pulls_view.rs` | as refurnish; a stack is folded outside "Needs you", which refurnish no longer does |
| Any other sort than "Ready to merge" and "Blocked": one flat list | `client/src/pull_list.rs` | as refurnish |
| Row: state, title, number, checks, review, size, author, labels, and the reason in words where it needs me | `pulls_view.rs`, `pulls_stack_view.rs` | as refurnish: no branch |
| Row that needs me: Merge, Review or Open in place of the time under the pointer; Merge asks once more for 3 s | `pull_need_view.rs`, `app/pull_review/row_merge.rs` | as refurnish; no Merge where it is part of a stack |
| The list as one column that builds only the rows near what is seen, and opens where it was left | `list_page_view.rs` (`column`, `scrolling`), for the issues too | ours: what follows the rows has to be a `Piece` of the column, because the column must be the last of what scrolls |
| Row: labels that do not fit fold into "+N" | `list_row_view.rs`, for the issues too | as refurnish: one, two or three by the row's width, none where its lines are narrower than 448 |
| Row: right click on the number (open on the host, copy the link) | `pull_list_rest_view.rs` | same: anywhere on the row, and Shift+F10 on it |
| Row: quick actions with Shift | `pull_review_view.rs` | same |
| Row: drag over "Close" closes several (writes) | `app/pull_review/sweep.rs` | same |
| Key: copy the link of the pull request that is open | `app/pulls/rest.rs` | same |
| First load: placeholder rows | `pull_list_rest_view.rs` | same: they do not pulse |
| Empty: no projects, "Add project" | `pulls_empty_view.rs` | same |
| Empty: no host signed in, "Open settings" | `pulls_empty_view.rs` | same |
| Empty: nothing matches the words, "Clear search" | `pulls_empty_view.rs` | same |
| Empty: filters match nothing, "Clear filters" | `pulls_empty_view.rs` | same |
| Empty: nothing open, "Show all" | `pulls_empty_view.rs` | same |
| Error with nothing read: Retry, "Open settings" on a sign-in failure | `pull_list_rest_view.rs` | same |
| Error over rows: "Showing the last pull requests loaded." | `pull_list_rest_view.rs` | same |
| Repositories that could not be read | `pulls_view.rs` | same |
| "Load more", then "Narrow your search to find more" | `pulls_view.rs` | same |

## Code tab

| Upstream | Ours | State |
|---|---|---|
| Scope menu: all commits or one, "Show more (N left)" | `pull_code_view.rs:438` | same |
| File count, hidden test files, "viewed" count and its notes | `pull_code_view.rs:321` | same |
| Side by side, wrap, whitespace, hide tests, collapse all | `pull_code_view.rs:483` | same |
| File tree, resizable, "Load more files" | `pull_code_view.rs:321`, `diff_tree.rs` | same |
| File header: fold, change kind, name, sizes, "viewed" box | `pull_code_view.rs:660` | same |
| File header: number of comments on the file | `pull_code_view.rs` | same; also shown in a narrow header |
| File header: "Changed since viewed" to be seen | `pull_code_view.rs`, with its words on hover | differs: not shown in a header under 512 points (upstream: under 288) |
| Lines the host withheld, "Load diff" | `pull_code_view.rs:757` | same |
| Unchanged lines opened | `client/src/pull_code/context.rs` | same |
| Comment on a line or a range, held for the review | `pull_lines_view.rs:200` | same |
| Held comment: discard | `pull_lines_view.rs:65` | same |
| Conversation: reply, resolve, react, edit, add to chat | `pull_talk_view.rs:258` | same |
| Conversation: "Load more comments", "N more replies · View on host" | `app/pull_more.rs`, `pull_comment_view.rs` | differs: the next read of the page folds what was loaded away again |
| Conversations not on the current diff | `pull_lines_view.rs:252` | same |
| Changed pictures | `pull_media_view.rs` | same |
| A link to a file and line opens there | `app/pull_code/link.rs` | same |
| Diff unavailable, no changes, "Show test files" | `pull_code_view.rs:593` | same |
| "Fix" / add to agent on a conversation | being built (`feat/native2-pull-ask`) | not mine |

## Timeline tab

| Upstream | Ours | State |
|---|---|---|
| Opened, merged, closed, review requested | `pull_timeline_view.rs:263` | same |
| Commits, their checks and changed lines, press to read one | `pull_timeline_view.rs` | as refurnish |
| Comments and conversations on lines, where they were begun, with reply, Resolve and reactions; several plain comments in a row fold into one line | `client/src/pull_timeline.rs` `with_talk`, `pull_timeline_view.rs` | as refurnish |
| How many comments and commits there are | `Main::pull_timeline_counts` | as refurnish |
| Reviews: verdict, "before the latest commits", text folded | `pull_timeline_view.rs:263` | same |
| A review's conversations, press to read the file | `pull_timeline_view.rs:476` | same |
| Add to chat, open on the host | `pull_timeline_view.rs:263` | same |
| Newest or oldest first | `pull_timeline_view.rs:23` | same |
| "New since you looked" | `pull_timeline_view.rs:140` | same |
| Who did it, with their picture | the first letter and the name | differs: no pictures of people are fetched anywhere in the app |
| The full date on a time | `client/src/pull_timeline.rs` `full_date`, on hover | same |
| Where it was scrolled to, on the way back | `pull_timeline_view.rs` | same |

## Header, checks, merge box, people, narrow

Upstream at the same pin: `PullRequestDetailPanel`, `-DetailCrumbs`,
`-ReadinessCard`, `-DetailActions`, `-ActionsMenu`, `-SummaryTab` (labels). Ours:
`git_actions/pull.rs`, `pull_branch_view.rs`, `pull_edit_view.rs`,
`pull_ask_view.rs`, `pull_code_view.rs:108` (tabs). "Writes" marks what changes
something on the host. Upstream has no assignees, milestone or linked issues.

### Header

It stands above the tabs, on every tab, and under the title one sentence says where the pull
request stands, with the button of what comes next (`Standing::sentence`, `git_actions/pull.rs`
`primary`), as in refurnish. On the Code tab it is always one line and the sentence: `DiffView`
says its scrolling only as it draws, without the app's state, so nothing can be folded by it.

| Upstream | Ours | State |
|---|---|---|
| Repository and "#44", a press opens each on the host | the same, `pull_head_view.rs` | same |
| State, a glyph and a word for draft, merged, closed | state and word | same |
| Title, edited in place (writes) | a button beside it | same |
| Author and how long ago it was updated | the same | same |
| Head and base, the head copied by a press | "base ← head", a press copies the head | same |
| Changed files, additions, deletions | | same |
| Private repository badge | | same |
| "New commits were pushed", "Load new commits" | | same; above the tabs, so also in Code, Guide and Timeline |
| "Approve" at the top (writes); it asks to be pressed again | the same, with the head that is shown | same |
| Number of threads linked to it | with a list that opens them | same |
| Ask a question, explain | in the menu of more actions | same |
| "Fix … in a thread" for all findings | in the menu | same |
| Check out in a worktree, or in this repository | "Check out", a button with a list | as refurnish |
| Tabs Summary, Guide, Timeline, Code, Artifacts; no counts | `pull_artifacts_view.rs` | differs: an HTML report shows its source only, no sandboxed preview |
| Refresh, open on the host, copy link, number, command | Refresh on the header, open on the number and in the menu, where the number and the command are copied too; "Copy link" stands in the row above the description | differs (place of the link) |
| Could not be loaded: Retry, "Open on GitHub" | `git_actions/pull.rs` `unread` | same |
| A short header once the page is scrolled | each tab folds it by its own scrolling (`Main::fold_pull_head`), and what is read stays where it is, however tall the short one gets by its buttons (`note_short_pull_head`); beside a workflow run the page has no tabs and the same header | same |
| "Allow edits from maintainers" (writes) | in the menu | same |

### Checks

| Upstream | Ours | State |
|---|---|---|
| One line: "All checks passed" or what failed, "N of M" passed | `pull_checks_view.rs` | same |
| Folded until pressed | `app/pull_checks.rs` | same |
| A run: sign, name, how long it took or its state in words | `pull_checks_view.rs` | same |
| "Awaiting approval" for a workflow held back | `client/src/pull_checks.rs` | same |
| "Fix in a thread" on a failing run | a new thread on a worktree of the pull request, or the thread beside the page | same |
| "Approve workflows to run" in the checks (writes) | `pull_branch_view.rs` | same |
| "No checks reported." | `pull_checks_view.rs` | same |
| Out of date against the list's read, "Refresh" | `app/pull_checks.rs` | same |
| A press opens the run | | same |

### Reviews

| Upstream | Ours | State |
|---|---|---|
| "Approved by X and N more", "Changes requested by …", "Waiting on reviews", "No reviews yet" | `pull_checks_view.rs` | same |
| "N of M approved" | `pull_checks_view.rs` | same |
| Each reviewer with the verdict, those who reviewed unasked too | the name and the verdict's sign, no picture | differs |
| Request a review (writes) | | same |

### Merge box

| Upstream | Ours | State |
|---|---|---|
| Conflicts with, checking, no conflicts, N commits behind | a folded row | same |
| Number of commits beside it | `pull_checks_view.rs` | same |
| Update branch, update with rebase (writes) | rebase asks twice | same |
| Resolve conflicts in a thread | the thread beside the page, or from the list a new thread on the pull request's own checkout | same |
| Merge, by the method, on a second press (writes) | | same |
| Auto-merge instead while checks have not passed (writes) | | same |
| Ready for review (writes) | | same |
| Methods in a menu beside the button; "Merge now" and "Enable auto-merge" where they are not next | the list holds the methods, the menu of more actions the other two; updating stays on the page | differs (place) |
| "… is on: the host merges this once its requirements are met" | `pull_checks_view.rs` | same |
| Queued with place and state; remove, disable (writes) | | same |
| Merged into, closed without merging | | same |
| Reopen, revert, delete branch, convert to draft, close (writes) | a row above the description | differs (place) |
| Deleting a branch is confirmed in a dialog | a second press | differs |
| A stack's merge button | | not mine |

### People and labels

| Upstream | Ours | State |
|---|---|---|
| Labels with their colour, picker (writes); "Add labels" when none | "Change labels" | same |
| Reviewer picker: search, groups, truncation | | same |

### Narrow

| Upstream | Ours | State |
|---|---|---|
| Header is one line each; branches and counts give way | title and counts wrap | same |
| Ask buttons are in the menu | the same | same |
| Merge methods are in the menu | in a menu beside the button | same |
| A check's name wraps | cut short | differs |
