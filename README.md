<img src="assets/icon.svg" width="64" height="64" alt="">

# talia

A server for coding agents, written in Rust. The web app of [T3 Code](https://t3.codes) runs on it unchanged. In development: `main` gets the code after each full check, the newest is on [`rewrite`](../../tree/rewrite).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="progress/calls-dark.svg">
  <img src="progress/calls-light.svg" width="760" alt="127 of 281 calls work on talia, over time">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="progress/areas-dark.svg">
  <img src="progress/areas-light.svg" width="760" alt="What works on talia, by area">
</picture>

Calls differ in size and importance, and a few won’t be built, so this isn’t the share of work done. At the last full check, all 1,934 tests passed, and so did the walk through the web app in a real browser.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="progress/speed-dark.svg">
  <img src="progress/speed-light.svg" width="760" alt="Memory and speed of talia against T3 Code's server">
</picture>

<sub>Measured on 22 December with invented data: 3,000 threads, a 925 MB database. Two runs each on a busy machine; T3 Code’s server is its packaged build on Node. talia does less so far. An earlier version of this graph compared with T3 Code’s server started from its sources, which needs more memory and starts slower.</sub>

## Known problems

Found in review and being fixed. Tests passing doesn’t cover them.

- Google Antigravity: a permission can still be answered after Stop, a session can resume in the wrong folder, and child processes can outlive it. Don’t use it yet.
- “Delete the worktree too?” can miss work in three rare cases: a submodule that was never checked out, a repository inside an ignored folder, and changes that Git keeps aside during an unfinished rebase or merge. Answer No if unsure.

## The native app

<img src="progress/app-a-thread-dark.png" width="760" alt="a thread dark">

<img src="progress/app-a-thread-light.png" width="760" alt="a thread light">

<sub>Updated every half hour while work goes on. Last change: 22 December 2026, 11:32 UTC. Created in [T3 Code](https://t3.codes).</sub>
<!-- 127/32/1934/845/app-a-thread-dark.png,app-a-thread-light.png/496 -->
