# talia-yaml, and what nests without end

A function that calls itself for each level of something somebody else wrote needs stack for each level, and a thread that outgrows its stack ends the whole process: the server with every agent, or the app. JavaScript throws there and only the one request fails. So whatever reads such content has a limit, and what is deeper is kept as plain text, or left out where only its fields count.

`talia-yaml` is that limit for YAML. `yaml-rust2` reads nested lists by recursion, so `is_bounded` goes through the events first, which needs no stack. It counts what an alias stands for too: each alias can nest one level deeper, and the reader copies what it stands for, letters and all, so that thirty short lines, or one long text with many aliases, are gigabytes. It also keeps a copy of everything that has an anchor. A text beyond the limits is treated as one that is not YAML: that skill or that template is missing, the others are there. Only a `config.yml` of the issue templates fails the whole list, as one that cannot be read does upstream too. Whoever reads YAML from a repository or a skill calls it first.

| Content | Limit |
| --- | --- |
| Markdown of messages, for find (`talia-search` `find/segments.rs`) | 128 elements; deeper ones are left out and their text stays, blocks still apart |
| Markdown written to Jira (`talia-issues` `jira/markdown.rs`) | 128; a deeper element is one text, as it is written |
| YAML of skills and issue templates | 128 levels; 4 MiB copied for anchors and aliases, a value counted as 64 bytes and its letters |
| JSON (`talia-json`) | 1,000, as an error; read without recursion. `serde_json` alone stops at 128 |
| EPUB, DOCX, ODP and RTF (`talia-documents`) | cut off with a notice |
| Schemas of workflow results (`talia-run-output`) | counted by `enter` and `leave` |
| Globs | upstream's own limits |
| Conditions of shortcuts | upstream's 256 characters and 64 levels; the server checks the length as it decodes a rule, the app before it reads what is typed |
| HTML pages, PDF, sheets | read in a process of their own |
| Markdown in the app (Rune) | the parser has 128 for inline elements and 1,024 for blocks, of which 511 are drawn inside each other; the rest is text |
| `<details>` inside `<details>` in an answer (`details.rs` in the app) | 32 parts inside each other; what is deeper is shown without its folds, the titles as words |
| Labels inside labels in an answer (`directives.rs` in the app) | 128; the rest as written |

Not limited: chains of forks and of subagents, which only talia itself makes longer, and walks through folders. Most of those go by path, which is at most 4,096 bytes long; `remove_dir_all` goes by open folders, so that length does not hold for it.
