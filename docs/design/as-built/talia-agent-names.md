# talia-agent-names

What agents call talia and its tools. Upstream has "T3 Code", the server `t3-code` and tools `t3_*`; the agent of a thread here reads `talia` and `thread_send`.

**Only the agent's side is translated.** Everything that is stored, shown, counted, searched and sent over the wire has upstream's names, so that the unmodified web app and older threads work, and nothing that recognises a tool had to learn a second name. The other documents here name the tools as they are stored. The names meet at two places in each adapter: where an agent is told something (`text`, `texts`, `shown`) and where it calls something (`stored`, `stored_call`, `stored_server`).

- `data/tools.txt` is the one list. A tool without a second name keeps its own. A new tool of upstream's with `t3_` needs a line there.
- What is generated from upstream stays as generated and is renamed when it is read, after `offered` took out what a server does not have (that one knows stored names).
- `talia-mcp` shows talia's names to `Who::Agent` only. Linked machines, command lines and clients from outside a thread keep upstream's. A tool's answer and its errors are renamed as they go out (`words::for_agent`), but not what people and agents wrote in threads: `OWN_WORDS` lists the fields that are the server's own words. `talia_import` speaks of the real T3 Code, and its answers are left alone.
- An agent that calls a tool by its old name still reaches it, and it is listed once.
- `WHOSE_TOOLS` is told to every agent that has the tools: the names of many (`preview_open`, `delegate_task`) do not say whose they are, and a person says "use the talia tool".
- `ASK_*` goes right after it and says when to ask the person. Codex lists `request_user_input` in every mode but refuses it outside Plan mode (`codex-cli` 0.177.3, without the feature `default_mode_request_user_input`), and some of its models have `request_user_input_async` in every mode, so its words go by the thread's mode. ACP, OpenCode, Muse and Pi are not named a tool, since which they have is not known. OpenCode on a server that the person runs gets this rule and nothing about tools. Not told: a provider's own subagents, which report to their lead, and an ACP turn that is a slash command, as words behind a command can be read as its arguments (the next message has it). Where upstream tells an agent to "ask the user" what another thread asks, `text` adds with what; the refusal itself keeps upstream's words, as people read it.
- `OLD_NAMES_NOTE` goes to an agent whose own transcript has calls by the old names (Claude, Codex).

**Trust hangs on the server's name**, which is why no other server may have it:

| Agent | Another server called `talia` |
| --- | --- |
| any, set up in talia's settings | is given as `talia-2` (`agent_tools::rename_reserved`); the same for `t3-code`, the two `-direct` names and names that begin with `talia_`. A person's rules in Claude's settings for such a server need the new name |
| Claude, in the person's own files | the session does not start beside it and says what to do |
| Codex, in `config.toml` | keeps its name; this server is given as `t3-code`, and only the names the thread was loaded with are trusted. The same when Codex cannot say what its configuration has: it then goes on applying what the person set for the whole server. Rules for single tools have old names that match nothing there, so the person is told |
| Antigravity | the same; every server that agy ever named counts, also one that is gone |

Rules of a person's Claude settings for `mcp__t3-code__…` count for the new names too, denials first of all: settings that cannot be read are said to the person. Hooks, agents and skills are not rewritten, and **a hook that forbids by an old name does not stop the call until its owner changes it**. The person is told so once for each file, before the first turn that is given the new names (`talia-claude/src/old_names.rs`, `talia-codex/src/old_names.rs`). Looked through are:

- Claude: hooks in every settings file and in the plugins that are switched on, the scripts these hooks call, `tools`, `disallowedTools` and `hooks` of agents, `disallowed-tools` and `hooks` of skills and commands. A skill's `allowed-tools` only allows, and talia allows its own tools anyway.
- Codex: `hooks.json`, `[hooks]` in `config.toml`, plugins that are switched on, and the files of agents (`agents/*.toml`), which can have hooks and restrict an MCP server's tools. Codex names the turn only when it runs, so the notice comes right after the start and before the model's first words. What `config.toml` says of `mcp_servers.t3-code` about which tools may be used, and how, is given to the new server with the new names (`old_names::restrictions`).
- A matcher is tried on the old and the new name of each tool, so `mcp__t3.*` is found as well.
- Not looked through: what Kiro, Antigravity, Muse and other ACP agents keep in files of their own. OpenCode's own rules never counted, as the session's come after them.

**What holds an old name back:** `talia-source-rules` (`names.rs`) looks at every sentence in the sources, and each adapter has a test that what it tells an agent has none (`old_name`; `ALLOWED` lists what may stay, with reasons). Recordings of upstream are compared through `told` and `texts`, so all else in them still counts.
