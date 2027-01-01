<img src="assets/icon.svg" width="64" height="64" alt="">

# talia: a native app for coding agents, written in Rust

talia is a free, open source desktop app for Claude Code, Codex, Antigravity, OpenCode and Kiro. See how it works with [Claude Code](https://talialabs.dev/claude-code), [Codex](https://talialabs.dev/codex), [Antigravity](https://talialabs.dev/antigravity), [OpenCode](https://talialabs.dev/opencode), [Kiro](https://talialabs.dev/kiro), how to install it on [Linux](https://talialabs.dev/linux), and how it compares as a [T3 Code alternative](https://talialabs.dev/t3-code). Your agents work side by side in one window, with your own accounts. It is an alpha for Macs with Apple silicon and for 64-bit Linux PCs.

**[Website](https://talialabs.dev/)** · **[Download for Mac](https://talialabs.dev/download/mac)** · **[Download for Linux](https://talialabs.dev/download/linux)** · [All versions](https://github.com/talialabs/talia/releases) · [Docs](https://talialabs.dev/docs) · [What is talia?](https://talialabs.dev/about)

<a href="https://talialabs.dev/">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://talialabs.dev/app/panes-dark.webp">
  <img src="https://talialabs.dev/app/panes-light.webp" alt="The talia app with its window split in four: Claude Code, Codex, OpenCode and Kiro at work, each in a pane of its own">
</picture>
</a>

<sub>The real app. The projects in it are invented.</sub>

## How fast it is

<!-- benchmarks: site/benchmarks.mjs writes this -->
| Both apps on the same Macs, 1 January 2027 | talia | T3 Code |
| --- | ---: | ---: |
| Memory while four agents answer | **140 MB** | 871 MB |
| Start, until the list and a page show | **1.00 s** | 4.30 s |
| Start, until nothing changes any more | **1.68 s** | 5.39 s |
| Open a thread of 30,000 items | **262 ms** | 673 ms |
| Processor at rest | **0.6 %** | 3.3 % |
| Words found in a thread of 30,000 items | **1.46 s** | 2.29 s |

T3 Code is clearly better in none of the 188 numbers we compare on Mac and Linux, and eight have no clear winner. They are 74 different measurements, most of them in two or three setups. We promise: everything in talia will become faster and smoother than in T3 Code.

<sub>The middle of twelve rounds with invented data, on three virtual Macs of GitHub’s (M1, 3 cores): talia 0.1.0-rehearsal.82 and T3 Code 0.1.19-nightly.20261231.7098. The agents are played by a script, and their own memory is not counted. [Every number, and how it is taken](https://talialabs.dev/benchmarks). [How to repeat it](bench/apps/README.md).</sub>
<!-- /benchmarks -->

## What it does

- **Split panes.** Several threads side by side, with terminals, files and a browser.
- **All your computers.** Agents run on your desk or on a server, and their threads stand in one app.
- **Your limits.** What is left of your Claude and Codex accounts, and when each one starts again.
- **Git worktrees.** A thread can have its own, so two agents don’t edit the same files.
- **Review.** See what changed, comment on lines, commit, and open or review pull requests.

## Get it

**[Download for Mac](https://talialabs.dev/download/mac)** (Apple silicon, macOS 13 or newer) or **[for Linux](https://talialabs.dev/download/linux)** (64-bit Intel and AMD). The [docs](https://talialabs.dev/docs) tell how to install it.

You need your own account for each agent, and git. The Linux app is not signed. There is no version for Intel Macs or Windows yet. talia has no telemetry.

## Under the hood

The app draws itself, without a web page in a window, and has its server inside. Both are written in Rust. The web app of [T3 Code](https://t3.codes), made by others, runs on that server unchanged. [docs/running.md](docs/running.md) tells how to run the server by itself on another machine.

It is an alpha that changes every day: each finished fix goes onto `main`, and all of it is tested every four hours. The branch [`progress`](../../tree/progress) shows how far it is, with the known problems.

[MIT license](LICENSE). <sub>Created in [T3 Code](https://t3.codes).</sub>
