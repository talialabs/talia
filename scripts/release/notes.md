talia @VERSION@ is an early pre-release: a server written in Rust for the web app of T3 Code (pingdotgg/t3code, MIT licence), which is inside, unchanged. Your agents run with the logins you already have.

**Works:** threads with Claude, Codex, Antigravity, OpenCode, Kiro, Pi, Muse Code, fx and agents from the ACP Registry; projects and worktrees, terminals, diffs, commit and push, GitHub pull requests, scheduled and delegated tasks. `talia import` copies the projects and threads of T3 Code, and changes nothing there.

**Does not work**
- Cursor and Grok do not run. OpenCode 2 is refused.
- Codex accounts added with "add account" do not run; accounts that `codex` itself holds do.
- On GitLab pull requests can only be read; Forgejo, Bitbucket and Azure DevOps have none.
- A server that runs as a service is updated by a press in the app or with `talia update`, one started by hand with `talia update` alone. The Linux desktop app updates itself and the server beside it when you press, a Mac app only when it is signed; else it tells you of a newer version, and you download it.
- Some parts were tried only against stand-ins, not the real service.

**Downloads** (each has a README)
- Linux x64 and arm64: the server. glibc 2.34 or newer.
- macOS, Apple silicon: the server. Less tried than on Linux, and unsigned.
- Mac app (Apple silicon, macOS 13 or newer; `.dmg` to install it, the `.zip` is for its own updates) and Linux desktop app (x64): a window onto a talia server, with one that it starts by itself. Early.
- @MAC_APP@

**Unpack** a Linux download with `tar -xzf <file>`.
**Check** a download, with `SHA256SUMS` beside it: `sha256sum -c SHA256SUMS --ignore-missing`, on a Mac `shasum -a 256 -c SHA256SUMS --ignore-missing`.
**Where it was built:** `gh attestation verify <file> --repo talialabs/talia` (a signed Mac app has no such record: it was signed on a Mac).
