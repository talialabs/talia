<img src="assets/icon.svg" width="64" height="64" alt="">

# talia

A server for coding agents, written in Rust. The web app of [T3 Code](https://t3.codes) runs on it unchanged. In development: `main` gets the code after each full check, the newest is on [`rewrite`](../../tree/rewrite).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="progress/calls-dark.svg">
  <img src="progress/calls-light.svg" width="760" alt="talia answers 278 of 281 calls, over time">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="progress/areas-dark.svg">
  <img src="progress/areas-light.svg" width="760" alt="Calls that talia answers, by area">
</picture>

An answered call isn’t always a working feature: a few only say that talia can’t do it, one won’t be built, and calls differ in size. So this isn’t the share of work done. At the last full check, all 4,856 tests passed, and so did the walk through the web app in a real browser.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="progress/speed-dark.svg">
  <img src="progress/speed-light.svg" width="760" alt="Memory and speed of talia against T3 Code's server">
</picture>

<sub>Measured on 22 December with invented data: 3,000 threads, a 925 MB database. Two runs each on a busy machine; T3 Code’s server is its packaged build on Node. talia does less so far. An earlier version of this graph compared with T3 Code’s server started from its sources, which needs more memory and starts slower.</sub>

## Known problems

Found in review and being fixed. Tests passing doesn’t cover them.

- Google Antigravity has only been tested with a scripted agent, not yet with the real one.
- Claude: scheduled wakeups and /loop are lost when the server restarts (as in T3 Code); tested with a scripted Claude only.

## The native app

<img src="progress/app-a-thread-dark.png" width="760" alt="a thread dark">

<img src="progress/app-a-thread-light.png" width="760" alt="a thread light">

<sub>Updated every half hour while work goes on. Last change: 23 December 2026, 07:32 UTC. Created in [T3 Code](https://t3.codes).</sub>
<!-- 278/0/4856/3144/app-a-thread-dark.png,app-a-thread-light.png/313 -->
