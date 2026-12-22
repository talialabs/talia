talia @VERSION@ is an early pre-release.

talia is a server written in Rust for the web app of T3 Code (pingdotgg/t3code, MIT licence). That web app is inside, unchanged. Your agents run with the logins you already have.

**What works**
- Threads with Claude, Codex, Antigravity, OpenCode, Kiro, Pi, Muse Code, fx and agents from the ACP Registry.
- Projects and worktrees, terminals, diffs, commit and push, pull requests on GitHub, scheduled and delegated tasks.
- `talia import` copies the projects and threads of T3 Code, and changes nothing there.

**What does not work**
- Cursor and Grok do not run. OpenCode 2 is refused.
- Codex accounts added with "add account" do not run; accounts that `codex` itself holds do.
- On GitLab pull requests can only be read; Forgejo, Bitbucket and Azure DevOps have none.
- talia has no button that updates itself: download the newer version.
- Some parts were tried only against stand-ins, not the real service.

**Downloads** (each has a README; checksums are in SHA256SUMS)
- Linux x64 and arm64: the server. glibc 2.35 or newer.
- macOS, Apple silicon: the server. Less tried than on Linux, and unsigned.
- Mac app (Apple silicon, macOS 13 or newer) and Linux desktop app (x64): a window onto a talia server. Early.
- @MAC_APP@

**Check a download:** `sha256sum -c SHA256SUMS --ignore-missing`, and for where it was built
`gh attestation verify <file> --repo talialabs/talia` (not for a Mac app signed by Apple).
