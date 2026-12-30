# What is read again, and when: the native app against T3 Code

T3 Code at the pin (e6cb4d2). To be gone through again with the next pin. "Shown" = when it comes on the screen and the answer is older than the
time given. "Return" = the window comes to the front, 10 s at the least after the last read. T3
Code's clocks marked * stop while the window is hidden and after 6 minutes without a key or pointer.
The native app has the same brakes (`app/in_use.rs`), and nothing is read by a clock under the
settings or the usage page, nor for a details card that is not drawn (`Main::card_drawn`). On a new connection T3 Code reads everything on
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
| Linked issue: row, card, list, tab | shown 30 s | shown 30 s, and 1 min (closed 10 min) where read together | 30 s, together too | wanted difference |
| Pull request in the details card | detail 10 min*, checks 45/60 s*, return | same, and on the server's word; also when the thread list says something new of it: at once if the last read is 65 s old, and once more a minute later, as the server may hold an older answer | as above | wanted difference |
| Linked pull requests in rows | server's sync: 1 min, quiet ones 5 min | same | | same |
| Pull request known by its branch, in rows | 60 s, rows in sight | 60 s, all rows, hidden too | answers from what it holds | same cost at GitHub (none) |
| Threads linked to a pull request or an issue | shown at once, server's word (`pullRequests.subscribeLinkedThreadRefreshes`); 10 s with an older server | server's word (`app/link_watch.rs`), and with each read of the page; an older server: only with each read | our own server knows them | same, but for older servers |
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
| Usage limits of the accounts | server: every 5 min by the setting, and after a reset until a reading names a later one or none (`registry/overdue.rs`: 5 s after it, then 5, 15, 30, 60, 60, 120 s and each 5 min later); the usage page when it opens | same, the page at most each 5 min by itself | | same |
| Workflow runs, and the run that is open | the server's stream; the run when the list says that it changed | same, and when the page opens | | same |
| New version of the app | 1 h | 10 min | | wanted (`app/releases.rs`) |

## GitHub's side of one hour

Counted by `crates/talia-pull-requests/tests/upstream/hour.mjs`: T3 Code's own services on a scripted
GitHub and a clock moved by hand, asked at the times above; talia's server asks the same for the same
calls (`it::answers`, `it::against_recording`). An hour in use, one linked pull request that somebody
works on, one linked issue. Requests, and in brackets the points of GitHub's published rule and the
REST requests, where "free" is a 304. "Before" is the app that read once (before #339, #340 and #353).

| One hour | Apps | T3 Code | Native before | Native now |
|---|---|---|---|---|
| thread open with its details card, checks at rest | 1 | 245 (122; REST 64, free 59) | 66 (63; REST 3) | 304 (181; REST 64, free 59) |
| | 2 | 423 (182; REST 123, free 118) | 67 (64; REST 3) | 482 (241; REST 123, free 118) |
| the same, checks running all hour | 1 | 311 (144; REST 86, free 81) | 66 (63; REST 3) | 370 (203; REST 86, free 81) |
| | 2 | 318 (147; REST 88, free 83) | 67 (64; REST 3) | 377 (206; REST 88, free 83) |
| list of pull requests | 1 | 40 (144; REST 4) | 4 (12; REST 1) | 40 (144; REST 4) |
| | 2 | 77 (288; REST 5) | 7 (24; REST 1) | 77 (288; REST 5) |
| list of issues | 1 | 12 (12) | 1 (1) | 12 (12) |
| | 2 | 24 (24) | 2 (2) | 24 (24) |
| app in the background | 1 or 2 | 60 (60) | 61 (61) | 61 (61) |

Above T3 Code in three places. Linked issues in sight are read each minute, 60 requests of one point an
hour for up to 64 issues of a repository, one app or two; T3 Code reads each once when it comes into
sight (ten linked issues: ten requests each time). One request in all for a row whose pull request
is known by its branch, as the native app looks at rows out of sight too. And, not in the table, each change that the thread
list tells of the card's pull request costs up to two more reads of its detail, at most one in 65 s, and one each 65 s while it fails. In the background it is the
server's own look at the linked pull request, each minute, in both; one that nobody touched for half an
hour is looked at every five minutes. Pull requests an agent watches come on top, 120 an hour each at
the most, the same in both. The second app asks 35 s after the first here; closer together they share
more. The read of linked issues is talia's own and is put in by its rule (one request, held for 30 s),
which `two_apps_that_look_every_minute_cost_what_one_does` tests.
