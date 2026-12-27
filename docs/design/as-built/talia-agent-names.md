# talia-agent-names

What agents call talia and its tools. Upstream has "T3 Code", the server `t3-code` and tools `t3_*`; the agent of a thread here reads `talia` and `thread_send`.

**Only the agent's side is translated.** Everything that is stored, shown, counted, searched and sent over the wire has upstream's names, so that the unmodified web app and older threads work, and nothing that recognises a tool had to learn a second name. The other documents here name the tools as they are stored. The names meet at two places in each adapter: where an agent is told something (`text`, `texts`, `shown`) and where it calls something (`stored`, `stored_call`, `stored_server`).

- `data/tools.txt` is the one list. A tool without a second name keeps its own. A new tool of upstream's with `t3_` needs a line there.
- What is generated from upstream stays as generated and is renamed when it is read, after `offered` took out what a server does not have (that one knows stored names).
- `talia-mcp` shows talia's names to `Who::Agent` only. Linked machines, command lines and clients from outside a thread keep upstream's. A tool's answer and its errors are renamed as they go out (`words::for_agent`), but not what people and agents wrote in threads: `OWN_WORDS` lists the fields that are the server's own words. `talia_import` speaks of the real T3 Code, and its answers are left alone.
- An agent that calls a tool by its old name still reaches it, and it is listed once.
- `WHOSE_TOOLS` is told to every agent that has the tools: the names of many (`preview_open`, `delegate_task`) do not say whose they are, and a person says "use the talia tool".
- `OLD_NAMES_NOTE` goes to an agent whose own transcript has calls by the old names (Claude, Codex).

**Trust hangs on the server's name**, which is why no other server may have it:

| Agent | Another server called `talia` |
| --- | --- |
| any, set up in talia's settings | is given as `talia-2` (`agent_tools::rename_reserved`); the same for `t3-code`, the two `-direct` names and names that begin with `talia_` |
| Claude, in the person's own files | the session does not start beside it and says what to do |
| Codex, in `config.toml` | keeps its name; this server is given as `t3-code`, and only the names the thread was loaded with are trusted |
| Antigravity | the same; every server that agy ever named counts, also one that is gone |

Rules of a person's Claude settings for `mcp__t3-code__…` count for the new names too, denials first of all: settings that cannot be read are said to the person. Hooks and agent definitions are not rewritten; the person is told once, by file (`talia-claude/src/old_names.rs`).

**What holds an old name back:** `talia-source-rules` (`names.rs`) looks at every sentence in the sources, and each adapter has a test that what it tells an agent has none (`old_name`; `ALLOWED` lists what may stay, with reasons). Recordings of upstream are compared through `told` and `texts`, so all else in them still counts.
