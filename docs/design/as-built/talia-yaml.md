# talia-yaml, and what nests without end

A function that calls itself for each level of something somebody else wrote needs stack for each level, and a thread that outgrows its stack ends the whole process: the server with every agent, or the app. JavaScript throws there and only the one request fails. So whatever reads such content has a limit, and what is deeper is kept as plain text, or left out where only its fields count.

`talia-yaml` is that limit for YAML. `yaml-rust2` reads nested lists by recursion, so `is_bounded` goes through the events first, which needs no stack. It counts what an alias stands for too: each alias can nest one level deeper, and the reader copies what it stands for, so that thirty short lines are gigabytes. A text beyond the limits is treated as one that is not YAML: that skill or that template is missing, the others are there. Whoever reads YAML from a repository or a skill calls it first.

| Content | Limit |
| --- | --- |
| Markdown of messages, for find (`talia-search` `find/segments.rs`) | 128 elements; deeper ones are left out and their text stays, blocks still apart |
| Markdown written to Jira (`talia-issues` `jira/markdown.rs`) | 128; a deeper element is one text, as it is written |
| YAML of skills and issue templates | 128 levels, 65,536 values from aliases |
| JSON (`talia-json`) | 1,000, as an error; read without recursion. `serde_json` alone stops at 128 |
| EPUB, DOCX, ODP and RTF (`talia-documents`) | cut off with a notice |
| Schemas of workflow results (`talia-run-output`) | counted by `enter` and `leave` |
| Globs, conditions of shortcuts | upstream's own limits |
| HTML pages, PDF, sheets | read in a process of their own |
| Markdown in the app (Rune) | the parser has 128 for inline elements and 1,024 for blocks, of which 511 are drawn inside each other; the rest is text |
| Labels inside labels in an answer (`directives.rs` in the app) | 128; the rest as written |

Not limited: walks through folders (a path is at most 4,096 bytes), chains of forks and of subagents, which only talia itself makes longer.
