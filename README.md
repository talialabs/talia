<img src="assets/icon.svg" width="64" height="64" alt="">

# talia

**[talialabs.dev](https://talialabs.dev/)**: what talia is, and the downloads for Mac and Linux.

A server for coding agents, written in Rust. The web app of [T3 Code](https://t3.codes) runs on it unchanged. In development: each finished fix goes onto `main`, and all of it is tested every four hours.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/talialabs/talia/progress/progress/calls-dark.svg">
  <img src="https://raw.githubusercontent.com/talialabs/talia/progress/progress/calls-light.svg" width="760" alt="How many of the web app's calls talia answers, over time">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/talialabs/talia/progress/progress/areas-dark.svg">
  <img src="https://raw.githubusercontent.com/talialabs/talia/progress/progress/areas-light.svg" width="760" alt="Calls that talia answers, by area">
</picture>

An answered call isn’t always a working feature: a few only say that talia can’t do it, one won’t be built, and calls differ in size. So this isn’t the share of work done.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/talialabs/talia/progress/progress/speed-dark.svg">
  <img src="https://raw.githubusercontent.com/talialabs/talia/progress/progress/speed-light.svg" width="760" alt="Memory and speed of talia against T3 Code's server">
</picture>

<sub>Measured on 22 December with invented data: 3,000 threads, a 925 MB database. Two runs each on a busy machine; T3 Code’s server is its packaged build on Node. talia does less so far.</sub>

The branch [`progress`](../../tree/progress) has the graphs, the known problems and pictures of the native app. It is drawn anew every half hour while work goes on.

<sub>Created in [T3 Code](https://t3.codes).</sub>
