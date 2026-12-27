<img src="assets/icon.svg" width="64" height="64" alt="">

# talia: a native app for coding agents, written in Rust

talia is a free, open source desktop app for Claude Code, Codex, Antigravity, OpenCode and Kiro. See how it works with [Claude Code](https://talialabs.dev/claude-code), [Codex](https://talialabs.dev/codex) and [T3 Code](https://talialabs.dev/t3-code). You run many agents side by side, each in its own thread, with your own accounts. It is an alpha for Macs with Apple silicon and for 64-bit Linux PCs.

**[Website](https://talialabs.dev/)** · **[Download for Mac](https://talialabs.dev/download/mac)** · **[Download for Linux](https://talialabs.dev/download/linux)** · [All versions](https://github.com/talialabs/talia/releases) · [Docs](https://talialabs.dev/docs) · [What is talia?](https://talialabs.dev/about)

<a href="https://talialabs.dev/">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://talialabs.dev/app/dark.webp">
  <img src="https://talialabs.dev/app/light.webp" width="760" alt="The talia desktop app: a list of threads on the left, on the right a coding agent’s answer with code and a table">
</picture>
</a>

## What it does

- **Many agents at once.** The list shows which ones work, wait for you or are done.
- **Git worktrees.** A thread can have its own, so two agents don’t edit the same files.
- **Review.** See what changed, comment on lines, commit, and open or review pull requests.
- **Terminal, files and a browser** next to the conversation, in tabs and panes.
- **Other machines.** Connect to talia on another computer and see its threads in the same app.

You need your own account for each agent, and git. The Linux app is not signed. There is no version for Intel Macs or Windows yet.

## The server

The app has its server inside, also written in Rust. The web app of [T3 Code](https://t3.codes), made by others, runs on it unchanged. In development: each finished fix goes onto `main`, and all of it is tested every four hours. [docs/running.md](docs/running.md) tells how to run the server by itself on another machine.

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
