# talia-watch

The system's file watcher (`notify`) on a thread of its own. Every crate that watches a folder goes through it:
talia-vcs, talia-settings, talia-codex, talia-sign-ins, talia-themes, talia-workflows. The file search has a watcher
of its own inside `fff-search`, which talia-files calls on the runtime's threads for blocking work.

## Why

On a Mac every watch and unwatch, and the drop of a watcher, ends a thread and waits for it. `notify` 9.0.0-rc.4 could
lose the word to end, and the wait then lasted for good. talia-vcs called it on a thread of the async runtime with a
lock held; the other threads came to wait for the lock, and the server answered nothing any more, not even SIGTERM.
9.0.1 cannot lose the word (`stop()` signals a source of the run loop, which stays signalled until the loop runs). A call can still
hang: a folder on a network disk that is gone holds it on every system.

## How

- `WatchThread::ask` waits for the answer without a thread, until the thread has ended no job for five seconds of
  the injected clock (settings: real time). Then it is an
  error, and as long as the job hangs every further `ask` is one at once. When the job ends after all, all works again.
- `tell`, and to drop the `WatchThread`, only send word. A thread that hangs is left behind; the end of the program does not wait for
  it, as it would for one of `spawn_blocking`.
- Who goes away while waiting leaves nothing: a job not begun is left out, and what one gave is dropped. talia-vcs returns
  a `FolderWatch`, whose drop sends the unwatch.

## What a person sees when it hangs

- A repository's status and branch are read as ever; what a terminal changes shows with the next refresh. The watch of
  a followed folder is tried again after one second, then after twice as long up to 30, and the branch is read when it works. A
  watch that is only to be renewed is heard until the new one is there.
- `settings.json`, `keybindings.json` and Codex's `auth.json` are looked at every two seconds, the sign-in link of Claude five
  times a second. Workflow definitions are read again with each look for a lost folder. Theme files put there by hand are not noticed.

## Not covered

Only the watcher's own calls. talia-settings still looks at its two files and their folders with calls that block a thread of the
runtime (`Watched`, `Folders::arm`), as many other places read files of the state folder.
