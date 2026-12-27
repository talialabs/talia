# What is read again, and when: the native app against T3 Code

T3 Code at the pin (e6cb4d2). To be gone through again with the next pin. "Shown" = when it comes on the screen and the answer is older than the
time given. "Return" = the window comes to the front, 10 s at the least after the last read. T3
Code's clocks marked * stop while the window is hidden and after 6 minutes without a key or pointer.
The native app has the same brakes (`app/in_use.rs`). On a new connection T3 Code reads everything on
the screen again; the native app what was lost, the lists on the screen, and the open pull request.

| Place | T3 Code app | Native app | Server holds (both) | |
|---|---|---|---|---|
| Open pull request: detail | shown 60 s, each 65 s, 5 min*, return, server's word | same (`app/commits/pulls/watch.rs`); each 65 s, so there is no use for the 5 min | 60 s, merged 10 min | same |
| its checks | 45 s* while some run, else 60 s*; return | same; the first ones come with the detail | 15 s | same |
| its conversation, commits | shown 60 s, and when the detail's `updatedAt` moves | same | 60 s | same |
| its stack | shown 60 s, server's word | same | 60 s | same |
| its diff | shown 60 s | when head or `updatedAt` of the detail moves | 60 s | same in effect |
| Server's word (`pullRequests.subscribeRefreshes`: turn, push, change, checks run again) | followed | the open page and the list follow it | | same |
| List of pull requests | shown 30 s, 5 min*, return, server's word | same (`app/lists_watch.rs`); shown: each time the page is opened | 30 s | same |
| List of issues | shown 30 s, 5 min*, return; the pages of "Load more" too | same; shown: each time the page is opened | none | same |
| Linked issue: row, card, list, tab | shown 30 s | shown 30 s, and 1 min (closed 10 min) where read together | 30 s, together: none | wanted difference |
| Pull request in the details card | detail 10 min*, checks 45/60 s*, return | same, and on the server's word; also when the thread list says something new of it: at once if the last read is 65 s old, and once more a minute later, as the server may hold an older answer | as above | wanted difference |
| Linked pull requests in rows | server's sync: 1 min, quiet ones 5 min | same | | same |
| Pull request known by its branch, in rows | 60 s, rows in sight | 60 s, all rows, hidden too | answers from what it holds | same cost at GitHub (none) |
| Threads linked to a pull request | at once and on the server's word | with a press of Refresh, the server's word on the pull request, a new connection | | stale, small |
| Watched pull requests | server: 2 min, 30 s while checks run | same | 15 s | same |
| Labels, reviewers | shown 60 s | each time the menu opens | | same |
| Files ticked as viewed | shown 15 s | with the diff | 15 s | tiny |
| Artifacts | shown 60 s | once a head commit, Refresh | 60 s | tiny |
| Guide being written | 5 s | 5 s | | same |
| Git status, branch's pull request | server's push; fetch 30 s, backing off | same | 60 s, none open 5 min | same |
| Diff of the checkout | shown and return (10 s), after changes | when the server says the checkout changed | | small |
| Settings, source control | return | opened, changed, new connection | 10 s | small |
| Machine load | 15 s | 15 s | | same |
| Card over a link to a pull request or an issue, in a message | each time it opens: 60 s, issue 30 s | same (`app/links.rs`) | as above | same |
| Comment or commit such a link names | with the card, 60 s | same | 60 s | same |
| Sign-in and installation of an agent | the server's stream | same | | same |
| Usage limits of the accounts | server: every 5 min by the setting; the usage page when it opens | same, the page at most each 5 min by itself | | same |
| Workflow runs, and the run that is open | the server's stream; the run when the list says that it changed | same, and when the page opens | | same |
| New version of the app | 1 h | 10 min | | wanted (`app/releases.rs`) |

## GitHub's side of one hour

Counted before the open page and the lists had their clocks; to be counted again with the details card.

T3 Code's own `PullRequestService` on a scripted GitHub and a clock of its own, asked at the times
above; talia's server asks the same for the same calls (`it::answers`, `it::against_recording`).
Points by GitHub's published rule, from the query texts. "Free" is a 304.

| 20 linked, 5 watched (one with running checks), one open page with running checks, the list | Requests | GraphQL points | REST counted / free |
|---|---|---|---|
| T3 Code, one app | 577 | 458 | 125 / 116 |
| T3 Code, two apps on one server | 817 | 538 | 205 / 196 |
| native before, one app | 191 | 210 | 4 / 0 |
| native before, two apps on one server | 191 | 210 | 4 / 0 |

Of it, alone: linked 60 requests and 60 points; watched 120 and 120; the open page 361 and 134 (two
apps: 601 and 214); the list 40 and 144, with two apps too. The native app was cheap because it did
not look. Ten linked issues of one repository, by the clock and not run: T3 Code 10 requests and
points each time they come into sight; native 60 an hour while in sight, 120 with two apps.
