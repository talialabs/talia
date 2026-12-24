# talia-mac

Processes, their folders and their marks on a Mac, which has no `/proc`. One
helper for `talia-vcs`, `talia-claude-cli`, `talia-codex-client` and
`talia-workflows`; it builds and is tried on Linux too. What it means for a
person is in `macos.md`.

- `processes`: `/bin/ps -A`, with 5 seconds to answer. `None` when `ps` cannot
  be run, fails, hangs, prints a line that does not read, or a list without the
  server itself.
- `folders`: libproc through `sysinfo`. Only a path from the root is a folder.
- `carrying`: what has `NAME=value` in its environment (`KERN_PROCARGS2`).
- `arguments`: what a process was started with, also of Apple's own programs.
- `marked`: those of `carrying` that may be ended, and `end_marked`, which ends
  them: not what `selectMarkedMacOsDescendants` spares
  (`to_end`, with upstream's rows as its test). Differences: the list is of all
  processes, so the walk up to launchd stops at this server, which may itself
  be an app's; it takes the whole list, where upstream takes what started since
  the CLI; and before the kill the mark is asked for once more.
- `is_within`: by name, then by device and inode. `None` when a folder cannot
  be looked at.
