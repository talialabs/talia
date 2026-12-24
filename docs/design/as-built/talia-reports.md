# talia-reports

Reports of faults in talia itself, which upstream does not have. An agent files one with the tool `talia_report`, a person with `talia report`. Each is one JSON file in `<state>/reports`. **Nothing is sent**: the crate has no way to the network.

- `lib.rs`: what a report holds (fixed lists for kind and place, a tool's or command's name, three short texts), and `clean`, the filter.
- `scrub.rs`: upstream's `scrubFeedback.ts`, moved here from `talia-feedback`, which uses it for `t3_feedback`.
- `folder.rs`: the files. Only their owner reads them (0600, folder 0700); a file is written whole or not at all, and a link in its place is not followed. The server and the command take turns with a lock. The same fault (kind, place, subject and most words alike) is counted once more instead of kept twice. Agents may file 10 an hour; the folder holds 500.
- `build.rs`: release and commit from the package's `VERSION`, system and processor.

## Agents see it only when switched on

`talia report agents --set on` makes the file `agents-may-report` in the folder. Until then the tool is in no list and cannot be called, so every agent's list is upstream's. `talia-mcp` keeps its definition apart (`data/talia-tools.json`, `OWN`); `DEFINITIONS` stays upstream's. Clients outside a thread and other machines never see it, and work that a link started may not file one: this server does not know the other machine's names.

## The filter

`clean` takes out upstream's patterns (keys, e-mail addresses, paths, long random runs) and also web addresses, host names, internet addresses, `owner/name` after a host, and paths without a root. It is told every name the server knows: all projects with their folders and repositories, the calling thread's title and branch, the user's agent accounts, linked machines, this machine, its user and home. Words are matched whole and in any case. talia's own name, the agents' names and `main` are left in.

It is no promise: a name nobody told it of stays (`a_name_nobody_told_it_of_stays` says so). A text that is too long is refused, not cut, as a cut can leave half of a key.

## What is missing

- Sending a report on, and hearing what became of it.
- The command knows the machine's names and its own folder, not the server's projects.
